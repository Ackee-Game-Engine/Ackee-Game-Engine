//! Convolution reverb (Phase 83c): a bus heard through a recorded (or generated) room.
//!
//! The impulse response is cut into partitions of [`PARTITION`] samples and each is turned
//! into the frequency domain once. Input is taken in blocks of the same size; each block's
//! spectrum is kept in a delay line, multiplied with every partition's and summed, and one
//! inverse transform gives the block's output (uniformly partitioned overlap-save). The cost is
//! one forward and one inverse transform and `partitions × bins` complex multiplies a block,
//! however long the room.
//!
//! The transform is our own radix-2 FFT, its twiddles from `libm`, its butterflies in a fixed
//! order, so the reverb gives the same bytes on every machine and for any buffer size: input
//! goes through a FIFO in whole blocks, which costs [`PARTITION`] samples of latency (5.3 ms
//! at 48 kHz) and nothing else.
//!
//! [`ImpulseResponse::generated`] makes a room without a file: decaying noise, a different
//! seed per ear, low-passed more as it decays, which is what a hall's tail is like. A project
//! names its own response (a WAV or FLAC under the asset root) instead.

use std::f64::consts::PI;

/// Samples a partition, and a block of input, holds.
pub const PARTITION: usize = 256;
const FFT: usize = PARTITION * 2;
const BINS: usize = FFT / 2 + 1;

/// A complex number, `f32`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct C {
    re: f32,
    im: f32,
}

impl C {
    fn mul(self, o: C) -> C {
        C {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

/// An in-place radix-2 FFT of a fixed size, its tables made once.
#[derive(Debug, Clone)]
struct Fft {
    twiddles: Vec<C>,
    reverse: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        Self {
            twiddles: (0..n / 2)
                .map(|k| {
                    let a = -2.0 * PI * k as f64 / n as f64;
                    C {
                        re: libm::cos(a) as f32,
                        im: libm::sin(a) as f32,
                    }
                })
                .collect(),
            reverse: (0..n)
                .map(|i| i.reverse_bits() >> (usize::BITS - bits))
                .collect(),
        }
    }

    /// Forward (`inverse` false) or inverse, unscaled.
    fn run(&self, data: &mut [C], inverse: bool) {
        let n = data.len();
        for (i, &j) in self.reverse[..n].iter().enumerate() {
            if i < j {
                data.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= n {
            let step = n / size;
            for start in (0..n).step_by(size) {
                for k in 0..size / 2 {
                    let mut w = self.twiddles[k * step];
                    if inverse {
                        w.im = -w.im;
                    }
                    let a = data[start + k];
                    let b = data[start + k + size / 2].mul(w);
                    data[start + k] = C {
                        re: a.re + b.re,
                        im: a.im + b.im,
                    };
                    data[start + k + size / 2] = C {
                        re: a.re - b.re,
                        im: a.im - b.im,
                    };
                }
            }
            size *= 2;
        }
    }
}

/// A room's impulse response: left and right, at a sample rate.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpulseResponse {
    pub rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl ImpulseResponse {
    /// A generated room: `seconds` of decaying noise (falling 60 dB over `seconds`), darker
    /// as it decays, a different seed per ear.
    pub fn generated(rate: u32, seconds: f32, seed: u64) -> Self {
        let n = (f64::from(rate) * f64::from(seconds.max(0.01))) as usize;
        let ear = |seed: u64| {
            let mut state = seed;
            let mut low = 0.0f64;
            (0..n)
                .map(|i| {
                    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    let mut z = state;
                    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    z ^= z >> 31;
                    let white = (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
                    let t = i as f64 / n as f64;
                    // A one-pole low-pass that closes as the tail goes on.
                    let k = 0.9 - 0.8 * t;
                    low += k * (white - low);
                    let decay = libm::pow(10.0, -3.0 * t);
                    (low * decay * 0.25) as f32
                })
                .collect::<Vec<f32>>()
        };
        Self {
            rate,
            left: ear(seed),
            right: ear(seed ^ 0x5555_5555_5555_5555),
        }
    }

    /// A response from a sound file's samples: one channel used for both ears, or two.
    pub fn from_samples(rate: u32, channels: usize, interleaved: &[f32]) -> Self {
        if channels >= 2 {
            Self {
                rate,
                left: interleaved.iter().step_by(channels).copied().collect(),
                right: interleaved
                    .iter()
                    .skip(1)
                    .step_by(channels)
                    .copied()
                    .collect(),
            }
        } else {
            Self {
                rate,
                left: interleaved.to_vec(),
                right: interleaved.to_vec(),
            }
        }
    }

    /// Seconds long.
    pub fn seconds(&self) -> f64 {
        self.left.len().max(self.right.len()) as f64 / f64::from(self.rate.max(1))
    }
}

/// One ear's partitioned convolution.
#[derive(Debug, Clone)]
struct Channel {
    /// Each partition's spectrum.
    partitions: Vec<[C; BINS]>,
    /// The input blocks' spectra, newest at `head`.
    history: Vec<[C; BINS]>,
    head: usize,
    /// The last block of input, for overlap-save.
    last: [f32; PARTITION],
}

impl Channel {
    fn new(fft: &Fft, response: &[f32]) -> Self {
        let count = response.len().div_ceil(PARTITION).max(1);
        let partitions = (0..count)
            .map(|p| {
                let mut data = [C::default(); FFT];
                for (i, slot) in data.iter_mut().take(PARTITION).enumerate() {
                    slot.re = response.get(p * PARTITION + i).copied().unwrap_or(0.0);
                }
                fft.run(&mut data, false);
                let mut bins = [C::default(); BINS];
                bins.copy_from_slice(&data[..BINS]);
                bins
            })
            .collect::<Vec<_>>();
        Self {
            history: vec![[C::default(); BINS]; partitions.len()],
            partitions,
            head: 0,
            last: [0.0; PARTITION],
        }
    }

    fn block(&mut self, fft: &Fft, input: &[f32; PARTITION], output: &mut [f32; PARTITION]) {
        let mut data = [C::default(); FFT];
        for i in 0..PARTITION {
            data[i].re = self.last[i];
            data[PARTITION + i].re = input[i];
        }
        self.last = *input;
        fft.run(&mut data, false);
        let count = self.partitions.len();
        self.head = (self.head + count - 1) % count;
        self.history[self.head].copy_from_slice(&data[..BINS]);
        let mut sum = [C::default(); BINS];
        for p in 0..count {
            let spectrum = &self.history[(self.head + p) % count];
            let partition = &self.partitions[p];
            for b in 0..BINS {
                let m = spectrum[b].mul(partition[b]);
                sum[b].re += m.re;
                sum[b].im += m.im;
            }
        }
        // Back to a full spectrum (the input is real, so the upper half mirrors the lower).
        let mut full = [C::default(); FFT];
        full[..BINS].copy_from_slice(&sum);
        for b in BINS..FFT {
            let m = sum[FFT - b];
            full[b] = C {
                re: m.re,
                im: -m.im,
            };
        }
        fft.run(&mut full, true);
        let scale = 1.0 / FFT as f32;
        for i in 0..PARTITION {
            output[i] = full[PARTITION + i].re * scale;
        }
    }
}

/// A stereo convolution reverb: [`PARTITION`] samples late, wet only (the bus mixes it in).
#[derive(Debug, Clone)]
pub struct Convolver {
    fft: Fft,
    channels: [Channel; 2],
    input: [[f32; PARTITION]; 2],
    output: [[f32; PARTITION]; 2],
    filled: usize,
}

impl Convolver {
    pub fn new(response: &ImpulseResponse) -> Self {
        let fft = Fft::new(FFT);
        let channels = [
            Channel::new(&fft, &response.left),
            Channel::new(&fft, &response.right),
        ];
        Self {
            fft,
            channels,
            input: [[0.0; PARTITION]; 2],
            output: [[0.0; PARTITION]; 2],
            filled: 0,
        }
    }

    /// How many partitions each ear has.
    pub fn partitions(&self) -> usize {
        self.channels[0].partitions.len()
    }

    /// One stereo sample in, the reverb's out ([`PARTITION`] samples later).
    pub fn next(&mut self, input: [f32; 2]) -> [f32; 2] {
        let out = [self.output[0][self.filled], self.output[1][self.filled]];
        self.input[0][self.filled] = input[0];
        self.input[1][self.filled] = input[1];
        self.filled += 1;
        if self.filled == PARTITION {
            self.filled = 0;
            for ear in 0..2 {
                let input = self.input[ear];
                self.channels[ear].block(&self.fft, &input, &mut self.output[ear]);
            }
        }
        out
    }

    /// A block of stereo samples, each replaced by the reverb's.
    pub fn process(&mut self, samples: &mut [[f32; 2]]) {
        for s in samples {
            *s = self.next(*s);
        }
    }
}

/// What a bus's convolution is sent: a convolver made off the audio thread (none to stop),
/// and how much of it is mixed in.
type ConvolutionCommand = (Option<Box<Convolver>>, f32);

/// Sets a bus's convolution reverb from outside the renderer.
pub(crate) struct ConvolutionControl {
    sender: std::sync::mpsc::Sender<ConvolutionCommand>,
}

impl ConvolutionControl {
    pub(crate) fn set(&mut self, convolver: Option<Box<Convolver>>, mix: f32) {
        let _ = self.sender.send((convolver, mix));
    }
}

/// The effect every bus carries, off (and costing nothing) until it is sent a convolver.
pub(crate) struct ConvolutionEffectBuilder;

impl kira::effect::EffectBuilder for ConvolutionEffectBuilder {
    type Handle = ConvolutionControl;

    fn build(self) -> (Box<dyn kira::effect::Effect>, Self::Handle) {
        let (sender, receiver) = std::sync::mpsc::channel();
        (
            Box::new(ConvolutionEffect {
                receiver,
                convolver: None,
                mix: 0.0,
                retired: Vec::new(),
            }),
            ConvolutionControl { sender },
        )
    }
}

struct ConvolutionEffect {
    receiver: std::sync::mpsc::Receiver<ConvolutionCommand>,
    convolver: Option<Box<Convolver>>,
    mix: f32,
    /// Convolvers replaced, kept rather than freed on the audio thread (a handful at most:
    /// a project sets a bus's room rarely).
    retired: Vec<Box<Convolver>>,
}

impl kira::effect::Effect for ConvolutionEffect {
    fn on_start_processing(&mut self) {
        while let Ok((convolver, mix)) = self.receiver.try_recv() {
            if let Some(old) = std::mem::replace(&mut self.convolver, convolver)
                && self.retired.len() < 8
            {
                self.retired.push(old);
            }
            self.mix = mix;
        }
    }

    fn process(&mut self, input: &mut [kira::Frame], _dt: f64, _info: &kira::info::Info) {
        let Some(convolver) = &mut self.convolver else {
            return;
        };
        let mix = self.mix;
        for frame in input {
            let [l, r] = convolver.next([frame.left, frame.right]);
            frame.left += l * mix;
            frame.right += r * mix;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fft_round_trips_and_finds_a_tone() {
        let fft = Fft::new(64);
        let mut data: Vec<C> = (0..64)
            .map(|i| C {
                re: libm::cos(2.0 * PI * 5.0 * i as f64 / 64.0) as f32,
                im: 0.0,
            })
            .collect();
        let original = data.clone();
        fft.run(&mut data, false);
        assert!((data[5].re - 32.0).abs() < 1e-3, "{:?}", data[5]);
        assert!(data[6].re.abs() < 1e-3);
        fft.run(&mut data, true);
        for (a, b) in data.iter().zip(&original) {
            assert!((a.re / 64.0 - b.re).abs() < 1e-5);
        }
    }

    #[test]
    fn the_reverb_is_a_direct_convolution_a_partition_late() {
        let response = ImpulseResponse::generated(48_000, 0.05, 11);
        let input: Vec<f32> = (0..3_000)
            .map(|i| {
                if i % 700 == 3 {
                    1.0
                } else {
                    ((i * 37 % 101) as f32 / 101.0 - 0.5) * 0.2
                }
            })
            .collect();
        let mut convolver = Convolver::new(&response);
        let out: Vec<[f32; 2]> = input.iter().map(|&x| convolver.next([x, x])).collect();
        for (n, y) in out.iter().enumerate().skip(PARTITION) {
            let m = n - PARTITION;
            let mut reference = [0.0f64; 2];
            for k in 0..response.left.len().min(m + 1) {
                reference[0] += f64::from(response.left[k]) * f64::from(input[m - k]);
                reference[1] += f64::from(response.right[k]) * f64::from(input[m - k]);
            }
            assert!((f64::from(y[0]) - reference[0]).abs() < 2e-4, "left at {n}");
            assert!(
                (f64::from(y[1]) - reference[1]).abs() < 2e-4,
                "right at {n}"
            );
        }
        assert!(out[..PARTITION].iter().all(|s| *s == [0.0, 0.0]));
    }

    #[test]
    fn the_same_input_gives_the_same_bytes_in_blocks_of_any_size() {
        let response = ImpulseResponse::generated(48_000, 0.3, 5);
        let input: Vec<[f32; 2]> = (0..20_000)
            .map(|i| {
                let x = libm::sinf(i as f32 * 0.01) * 0.5;
                [x, -x]
            })
            .collect();
        let mut whole = input.clone();
        Convolver::new(&response).process(&mut whole);
        for block in [1usize, 64, 441, 1024] {
            let mut convolver = Convolver::new(&response);
            let mut out = input.clone();
            for chunk in out.chunks_mut(block) {
                convolver.process(chunk);
            }
            assert!(
                whole
                    .iter()
                    .zip(&out)
                    .all(|(a, b)| a[0].to_bits() == b[0].to_bits()
                        && a[1].to_bits() == b[1].to_bits()),
                "{block}"
            );
        }
    }

    #[test]
    fn a_generated_room_decays_by_sixty_decibels() {
        let room = ImpulseResponse::generated(48_000, 1.0, 1);
        let rms = |s: &[f32]| {
            (s.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
        };
        let start = rms(&room.left[..4_800]);
        let end = rms(&room.left[43_200..]);
        let fall = 20.0 * (end / start).log10();
        assert!((-70.0..-45.0).contains(&fall), "{fall}");
        assert_ne!(room.left, room.right);
    }
}

//! Binaural sound for headphones (Phase 83c): head-related impulse responses and a
//! deterministic convolution.
//!
//! # Where the responses come from
//!
//! No measured set is bundled. The measured sets that are free to use (MIT's KEMAR, the
//! CIPIC and SADIE databases) would have to be downloaded, and their terms read, by the owner;
//! until then the responses are **generated** from Brown and Duda's structural model ("A
//! Structural Model for Binaural Sound Synthesis", IEEE Trans. Speech and Audio Processing 6(5),
//! 1998), which is maths rather than data, so nothing here carries anyone's licence:
//!
//! - **The head** is a sphere of radius [`HEAD_RADIUS`]. Each ear (at ±100° azimuth, a little
//!   behind the head's middle, as the paper puts them) hears through a one-pole, one-zero
//!   shadow filter whose high-frequency gain `α(θ)` falls from +6 dB facing the source to
//!   -20 dB at 150° away from it, and after the delay a wave takes round the sphere
//!   (Woodworth's formula), so a source on the left reaches the left ear about 0.66 ms first.
//! - **The pinna** adds five short echoes whose delays move with azimuth and elevation (the
//!   paper's coefficients), which is what gives the response its elevation cues.
//!
//! The responses are [`HRIR_TAPS`] taps at [`HRTF_RATE`] Hz, made once for a grid every
//! [`AZIMUTH_STEP`]° of azimuth and [`ELEVATION_STEP`]° of elevation and kept in a table. A
//! sound uses the nearest grid point. A measured set can replace the table later without
//! changing the convolution: it is a table of the same shape ([`HrirSet`]).
//!
//! # The convolution
//!
//! [`Binaural`] convolves a mono signal with the left and right responses in the time domain,
//! one tap after another in the same order every time, in `f32`. When the direction changes,
//! the old and the new responses both run for [`CROSSFADE`] samples and the output fades from
//! one to the other, so a moving source does not click. Nothing depends on the buffer size, so
//! an offline render ([`render`]) gives the same bytes however it is cut up, and the tests hold
//! it to a straightforward full-length convolution.

use std::sync::OnceLock;

/// The head's radius in metres: Brown and Duda's average adult head.
pub const HEAD_RADIUS: f64 = 0.0875;
/// The speed of sound the model uses, metres a second.
const SPEED: f64 = 343.0;
/// The responses' sample rate.
pub const HRTF_RATE: u32 = 48_000;
/// Taps in each response: 2.67 ms at 48 kHz, longer than the longest delay round the head
/// (about 0.8 ms) plus the pinna's echoes and the shadow filter's tail.
pub const HRIR_TAPS: usize = 128;
/// The grid's spacing in degrees.
pub const AZIMUTH_STEP: f64 = 5.0;
pub const ELEVATION_STEP: f64 = 10.0;
/// The lowest and highest elevations on the grid.
pub const ELEVATION_MIN: f64 = -40.0;
pub const ELEVATION_MAX: f64 = 90.0;
/// Samples a change of direction crossfades over.
pub const CROSSFADE: usize = 64;

/// A direction from the listener: azimuth in degrees (0 ahead, 90 to the right, -90 to the
/// left) and elevation in degrees (0 level, 90 straight up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Direction {
    pub azimuth: f32,
    pub elevation: f32,
}

impl Direction {
    pub const AHEAD: Direction = Direction {
        azimuth: 0.0,
        elevation: 0.0,
    };

    /// The direction of `offset` (from the listener to the source) in the listener's frame,
    /// given its right, up and forward unit vectors.
    pub fn from_offset(
        offset: ackee_core::math::Vec3,
        right: ackee_core::math::Vec3,
        up: ackee_core::math::Vec3,
        forward: ackee_core::math::Vec3,
    ) -> Direction {
        let length = offset.length();
        if !(length > 1e-6 && length.is_finite()) {
            return Direction::AHEAD;
        }
        let to = offset / length;
        let (x, y, z) = (to.dot(right), to.dot(up), to.dot(forward));
        Direction {
            azimuth: libm::atan2f(x, z).to_degrees(),
            elevation: libm::asinf(y.clamp(-1.0, 1.0)).to_degrees(),
        }
    }
}

/// A table of responses on the grid: for each direction, the left and right ears' taps.
#[derive(Debug, Clone, PartialEq)]
pub struct HrirSet {
    azimuths: usize,
    elevations: usize,
    /// `[(elevation * azimuths + azimuth) * 2 + ear][tap]`, ear 0 left.
    taps: Vec<[f32; HRIR_TAPS]>,
}

impl HrirSet {
    /// The generated set (see the module's notes), made once.
    pub fn generated() -> &'static HrirSet {
        static SET: OnceLock<HrirSet> = OnceLock::new();
        SET.get_or_init(generate)
    }

    /// The grid point nearest a direction.
    pub fn nearest(&self, direction: Direction) -> usize {
        let azimuth = libm::fmod(f64::from(direction.azimuth) + 360.0, 360.0);
        let a = ((azimuth / AZIMUTH_STEP).round() as usize) % self.azimuths;
        let elevation =
            f64::from(direction.elevation).clamp(ELEVATION_MIN, ELEVATION_MAX) - ELEVATION_MIN;
        let e = ((elevation / ELEVATION_STEP).round() as usize).min(self.elevations - 1);
        e * self.azimuths + a
    }

    /// The left and right responses of a grid point.
    pub fn ears(&self, point: usize) -> (&[f32; HRIR_TAPS], &[f32; HRIR_TAPS]) {
        (&self.taps[point * 2], &self.taps[point * 2 + 1])
    }

    /// How many grid points it has.
    pub fn len(&self) -> usize {
        self.taps.len() / 2
    }

    pub fn is_empty(&self) -> bool {
        self.taps.is_empty()
    }
}

/// The angle in radians between a direction and an ear's axis.
fn ear_angle(azimuth: f64, elevation: f64, ear_azimuth: f64) -> f64 {
    let (a, e, ea) = (
        azimuth.to_radians(),
        elevation.to_radians(),
        ear_azimuth.to_radians(),
    );
    // Unit vectors: x right, y up, z ahead.
    let source = [
        libm::cos(e) * libm::sin(a),
        libm::sin(e),
        libm::cos(e) * libm::cos(a),
    ];
    let ear = [libm::sin(ea), 0.0, libm::cos(ea)];
    let dot = source[0] * ear[0] + source[1] * ear[1] + source[2] * ear[2];
    libm::acos(dot.clamp(-1.0, 1.0))
}

/// One ear's response for a direction.
fn response(azimuth: f64, elevation: f64, ear_azimuth: f64) -> [f32; HRIR_TAPS] {
    let rate = f64::from(HRTF_RATE);
    let theta = ear_angle(azimuth, elevation, ear_azimuth);
    let pi = std::f64::consts::PI;
    // The delay round the sphere (Woodworth), made never negative.
    let base = HEAD_RADIUS / SPEED;
    let delay = if theta < pi / 2.0 {
        base * (1.0 - libm::cos(theta))
    } else {
        base * (theta - pi / 2.0 + 1.0)
    };
    // A fractional delay: a Hann-windowed sinc 16 taps wide, starting 8 taps in.
    let mut taps = [0.0f64; HRIR_TAPS];
    let centre = 8.0 + delay * rate;
    for (n, tap) in taps.iter_mut().enumerate().take(40) {
        let x = n as f64 - centre;
        if x.abs() >= 8.0 {
            continue;
        }
        let sinc = if x.abs() < 1e-9 {
            1.0
        } else {
            libm::sin(pi * x) / (pi * x)
        };
        let window = 0.5 + 0.5 * libm::cos(pi * x / 8.0);
        *tap = sinc * window;
    }
    // The head's shadow: (2ω0 + αs) / (2ω0 + s), bilinear at the response's rate.
    let alpha_min = 0.1;
    let theta_min = 150f64.to_radians();
    let alpha =
        (1.0 + alpha_min / 2.0) + (1.0 - alpha_min / 2.0) * libm::cos(theta / theta_min * pi);
    let w0 = SPEED / HEAD_RADIUS;
    let k = 2.0 * rate;
    let norm = 2.0 * w0 + k;
    let (b0, b1, a1) = (
        (2.0 * w0 + alpha * k) / norm,
        (2.0 * w0 - alpha * k) / norm,
        (2.0 * w0 - k) / norm,
    );
    let (mut x1, mut y1) = (0.0, 0.0);
    for tap in taps.iter_mut() {
        let x = *tap;
        let y = b0 * x + b1 * x1 - a1 * y1;
        x1 = x;
        y1 = y;
        *tap = y;
    }
    // The pinna: five echoes, delays in samples at 44.1 kHz from the paper, moved to our rate.
    let rho = [0.5, -1.0, 0.5, -0.25, 0.25];
    let a = [1.0, 5.0, 5.0, 5.0, 5.0];
    let b = [2.0, 4.0, 7.0, 11.0, 13.0];
    let d = [1.0, 0.5, 0.5, 0.5, 0.5];
    // Azimuth measured from this ear's side, elevation as given.
    let side = (azimuth - ear_azimuth.signum() * 90.0).to_radians();
    let elevation_r = elevation.to_radians();
    let dry = taps;
    for k in 0..5 {
        let tau = (a[k] * libm::cos(side / 2.0) * libm::sin(d[k] * (pi / 2.0 - elevation_r))
            + b[k])
            * rate
            / 44_100.0;
        let whole = libm::floor(tau.max(0.0));
        let frac = tau.max(0.0) - whole;
        let whole = whole as usize;
        for (n, &x) in dry.iter().enumerate() {
            let from = n + whole;
            if from < HRIR_TAPS {
                taps[from] += rho[k] * (1.0 - frac) * x * 0.5;
            }
            if from + 1 < HRIR_TAPS {
                taps[from + 1] += rho[k] * frac * x * 0.5;
            }
        }
    }
    taps.map(|t| t as f32)
}

fn generate() -> HrirSet {
    let azimuths = (360.0 / AZIMUTH_STEP).round() as usize;
    let elevations = ((ELEVATION_MAX - ELEVATION_MIN) / ELEVATION_STEP).round() as usize + 1;
    let mut taps = Vec::with_capacity(azimuths * elevations * 2);
    for e in 0..elevations {
        let elevation = ELEVATION_MIN + e as f64 * ELEVATION_STEP;
        for a in 0..azimuths {
            let azimuth = a as f64 * AZIMUTH_STEP;
            let azimuth = if azimuth > 180.0 {
                azimuth - 360.0
            } else {
                azimuth
            };
            taps.push(response(azimuth, elevation, -100.0));
            taps.push(response(azimuth, elevation, 100.0));
        }
    }
    HrirSet {
        azimuths,
        elevations,
        taps,
    }
}

/// A mono signal convolved for both ears, following a direction that can change.
#[derive(Debug, Clone)]
pub struct Binaural {
    set: &'static HrirSet,
    /// The last [`HRIR_TAPS`] inputs, newest last, twice over so a window is one slice.
    history: Vec<f32>,
    at: usize,
    point: usize,
    /// The point being faded out, and how many samples of the fade are left.
    fading: Option<(usize, usize)>,
}

impl Binaural {
    pub fn new(direction: Direction) -> Self {
        let set = HrirSet::generated();
        Self {
            set,
            history: vec![0.0; HRIR_TAPS * 2],
            at: 0,
            point: set.nearest(direction),
            fading: None,
        }
    }

    /// Turns to a direction; the next [`CROSSFADE`] samples fade to it.
    pub fn set_direction(&mut self, direction: Direction) {
        let point = self.set.nearest(direction);
        if point != self.point {
            self.fading = Some((self.point, CROSSFADE));
            self.point = point;
        }
    }

    fn convolve(window: &[f32], taps: &[f32; HRIR_TAPS]) -> f32 {
        // window[HRIR_TAPS - 1] is the newest sample, which meets tap 0.
        let mut sum = 0.0f32;
        for k in 0..HRIR_TAPS {
            sum += taps[k] * window[HRIR_TAPS - 1 - k];
        }
        sum
    }

    /// One sample in, the two ears out.
    pub fn next(&mut self, input: f32) -> [f32; 2] {
        // A ring kept twice, so the last HRIR_TAPS samples are always one slice.
        self.history[self.at] = input;
        self.history[self.at + HRIR_TAPS] = input;
        self.at = (self.at + 1) % HRIR_TAPS;
        let window = &self.history[self.at..self.at + HRIR_TAPS];
        let (left, right) = self.set.ears(self.point);
        let mut out = [Self::convolve(window, left), Self::convolve(window, right)];
        if let Some((old, left_samples)) = self.fading {
            let (l, r) = self.set.ears(old);
            let previous = [Self::convolve(window, l), Self::convolve(window, r)];
            let t = 1.0 - left_samples as f32 / CROSSFADE as f32;
            out = [
                previous[0] + (out[0] - previous[0]) * t,
                previous[1] + (out[1] - previous[1]) * t,
            ];
            self.fading = (left_samples > 1).then_some((old, left_samples - 1));
        }
        out
    }

    /// A block of mono input to stereo output.
    pub fn process(&mut self, input: &[f32], output: &mut [[f32; 2]]) {
        for (x, y) in input.iter().zip(output.iter_mut()) {
            *y = self.next(*x);
        }
    }
}

/// Renders a mono signal binaurally offline: `directions` are `(sample, direction)` changes in
/// order, the first applying from the start.
pub fn render(input: &[f32], directions: &[(usize, Direction)]) -> Vec<[f32; 2]> {
    let first = directions.first().map_or(Direction::AHEAD, |d| d.1);
    let mut binaural = Binaural::new(first);
    let mut next = 1;
    let mut out = Vec::with_capacity(input.len());
    for (i, &x) in input.iter().enumerate() {
        while next < directions.len() && directions[next].0 <= i {
            binaural.set_direction(directions[next].1);
            next += 1;
        }
        out.push(binaural.next(x));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut state = seed;
        (0..n)
            .map(|_| {
                state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                (z >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
            })
            .collect()
    }

    fn energy(taps: &[f32]) -> f64 {
        taps.iter().map(|t| f64::from(*t).powi(2)).sum()
    }

    fn onset(taps: &[f32]) -> usize {
        let peak = taps.iter().fold(0.0f32, |p, t| p.max(t.abs()));
        taps.iter().position(|t| t.abs() > peak * 0.5).unwrap()
    }

    #[test]
    fn a_source_on_the_left_is_louder_and_earlier_in_the_left_ear() {
        let set = HrirSet::generated();
        let point = set.nearest(Direction {
            azimuth: -90.0,
            elevation: 0.0,
        });
        let (left, right) = set.ears(point);
        assert!(
            energy(left) > energy(right) * 2.0,
            "{} {}",
            energy(left),
            energy(right)
        );
        // Woodworth's delay for 90°: (a/c)(1 + π/2 - ...) between the ears, about 0.6 ms or
        // some 30 samples at 48 kHz.
        let itd = onset(right) as f64 - onset(left) as f64;
        assert!((20.0..40.0).contains(&itd), "{itd} samples");
        // Ahead, the two ears are the same.
        let (l, r) = set.ears(set.nearest(Direction::AHEAD));
        for (a, b) in l.iter().zip(r) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn the_convolution_matches_a_plain_full_length_one() {
        let input = noise(4_000, 7);
        let direction = Direction {
            azimuth: 35.0,
            elevation: 20.0,
        };
        let out = render(&input, &[(0, direction)]);
        let set = HrirSet::generated();
        let (left, right) = set.ears(set.nearest(direction));
        for (n, y) in out.iter().enumerate() {
            let mut reference = [0.0f64; 2];
            for k in 0..HRIR_TAPS.min(n + 1) {
                reference[0] += f64::from(left[k]) * f64::from(input[n - k]);
                reference[1] += f64::from(right[k]) * f64::from(input[n - k]);
            }
            assert!((f64::from(y[0]) - reference[0]).abs() < 1e-5, "left at {n}");
            assert!(
                (f64::from(y[1]) - reference[1]).abs() < 1e-5,
                "right at {n}"
            );
        }
    }

    #[test]
    fn the_same_input_gives_the_same_bytes_in_blocks_of_any_size() {
        let input = noise(9_000, 3);
        let moves = [
            (0, Direction::AHEAD),
            (
                2_500,
                Direction {
                    azimuth: 80.0,
                    elevation: 0.0,
                },
            ),
            (
                6_100,
                Direction {
                    azimuth: -150.0,
                    elevation: 40.0,
                },
            ),
        ];
        let whole = render(&input, &moves);
        for block in [1usize, 64, 333, 512] {
            let mut binaural = Binaural::new(Direction::AHEAD);
            let mut out = vec![[0.0f32; 2]; input.len()];
            let mut start = 0;
            let mut next = 1;
            while start < input.len() {
                let end = (start + block).min(input.len());
                // A direction change lands at the sample it was given for.
                let mut at = start;
                while at < end {
                    let stop = if next < moves.len() && moves[next].0 < end {
                        moves[next].0.max(at)
                    } else {
                        end
                    };
                    binaural.process(&input[at..stop], &mut out[at..stop]);
                    at = stop;
                    if next < moves.len() && moves[next].0 == at && at < end {
                        binaural.set_direction(moves[next].1);
                        next += 1;
                    }
                }
                start = end;
            }
            let same = whole
                .iter()
                .zip(&out)
                .all(|(a, b)| a[0].to_bits() == b[0].to_bits() && a[1].to_bits() == b[1].to_bits());
            assert!(same, "blocks of {block}");
        }
    }

    #[test]
    fn a_change_of_direction_crossfades_without_a_jump() {
        let input = vec![0.5f32; 2_000];
        let out = render(
            &input,
            &[
                (0, Direction::AHEAD),
                (
                    1_000,
                    Direction {
                        azimuth: 90.0,
                        elevation: 0.0,
                    },
                ),
            ],
        );
        let biggest = out
            .windows(2)
            .skip(200)
            .map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs()))
            .fold(0.0f32, f32::max);
        assert!(biggest < 0.05, "{biggest}");
    }

    #[test]
    fn the_table_is_made_the_same_every_time() {
        let a = generate();
        let b = HrirSet::generated();
        assert_eq!(&a, b);
        assert_eq!(a.len(), 72 * 14);
        // A hash of the table pinned, so a platform whose maths disagreed would fail here.
        let hash = a
            .taps
            .iter()
            .flatten()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, t| {
                (h ^ u64::from(t.to_bits())).wrapping_mul(0x100_0000_01b3)
            });
        assert_eq!(hash, 0xe10a_04a6_acd3_1fe9, "{hash:#018x}");
    }

    /// A moving source's render, hashed: the same bytes on every run and every machine whose
    /// `f32` arithmetic is IEEE 754's (the table is `libm`'s, the convolution adds in a fixed
    /// order).
    #[test]
    fn a_render_is_pinned() {
        let input = noise(48_000, 99);
        let moves: Vec<(usize, Direction)> = (0..24)
            .map(|i| {
                (
                    i * 2_000,
                    Direction {
                        azimuth: i as f32 * 15.0 - 180.0,
                        elevation: (i as f32 * 7.0) % 60.0 - 20.0,
                    },
                )
            })
            .collect();
        let out = render(&input, &moves);
        let hash = out.iter().flatten().fold(0xcbf2_9ce4_8422_2325u64, |h, s| {
            (h ^ u64::from(s.to_bits())).wrapping_mul(0x100_0000_01b3)
        });
        assert_eq!(hash, 0x374f_63f8_5160_bca0, "{hash:#018x}");
    }
}

//! Breachline's sound effects, synthesized, so the sample ships no recorded audio and no
//! licence along with it.
//!
//! Everything here is sine sweeps, filtered noise, summed harmonics and envelopes. Nothing is
//! read from disk and nothing is random at run time: the noise comes from a SplitMix64 seeded
//! per sound, so a rerun on any machine writes the same bytes and re-generating the checked-in
//! assets is never a dirty diff.
//!
//! [`every_sound`] is the one place to look a sound up by name; everything above it is the
//! handful of building blocks those entries are written in.
//!
//! The ambience beds are the one thing here that is not a one-shot: eight loops that play under
//! a level for as long as it lasts, so the seam between the last sample and the first has to be
//! inaudible. [`seamless`] is what makes it so.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::path::Path;

/// Frames a second for everything that is struck, fired or hit. One rate across the effects
/// keeps the mixer from resampling the sounds it plays dozens of at a time.
const RATE: u32 = 44_100;
/// The same, ready for the arithmetic, which is all done in `f64`.
const RATE_HZ: f64 = RATE as f64;

/// Frames a second for the ambience beds, which is half of everything else's.
///
/// Not a preference: a bed has to be six to ten seconds long before the ear stops hearing it
/// come round, and ten seconds of 16-bit mono at the full rate is the best part of a megabyte
/// of checked-in asset each, eight times over. There is nothing in wind, a fan, a drone or a
/// foundry above ten kilohertz that anyone will miss, and a clip carries its own rate into the
/// mixer, so the two or three beds playing at once are resampled and the fifty effects are not.
const BED_RATE: u32 = 22_050;

// --- The synth ------------------------------------------------------------------------------

/// SplitMix64: small, seedable, and the same everywhere, which `std`'s hashers and any
/// wall-clock seed are not. The assets are checked in, so the generator has to be a function of
/// its seed and of nothing else at all.
#[derive(Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xda3e_39cb_94b9_5bdb)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A sample in `[-1, 1)`, off the 53 bits an `f64` holds without rounding.
    fn signed(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// White noise through a one-pole low pass. The cutoff is most of the character of a noisy
/// sound here: 900 Hz is an explosion, 9000 Hz is a round hitting a bulkhead.
#[derive(Debug)]
struct Noise {
    rng: Rng,
    alpha: f64,
    state: f64,
}

impl Noise {
    fn new(seed: u64, cutoff: f64) -> Self {
        Self::at(RATE, seed, cutoff)
    }

    /// The same at a rate of its own, for the beds: a one-pole's coefficient is a cutoff *and*
    /// a rate, so a filter written for 44.1 kHz and run at half of it is an octave out.
    fn at(rate: u32, seed: u64, cutoff: f64) -> Self {
        Self {
            rng: Rng::new(seed),
            alpha: 1.0 - (-TAU * cutoff / f64::from(rate)).exp(),
            state: 0.0,
        }
    }

    /// One filtered sample. Call it exactly once a frame, even where an envelope is about to
    /// silence it, or the filter's state comes to depend on the envelope and the sound changes.
    fn tick(&mut self) -> f64 {
        self.state += self.alpha * (self.rng.signed() - self.state);
        self.state
    }
}

/// A one-pole high pass, for the sounds that want their bottom taken out rather than their top.
#[derive(Debug)]
struct HighPass {
    alpha: f64,
    state: f64,
}

impl HighPass {
    fn new(cutoff: f64) -> Self {
        Self::at(RATE, cutoff)
    }

    /// At a rate of its own; see [`Noise::at`].
    fn at(rate: u32, cutoff: f64) -> Self {
        Self {
            alpha: 1.0 - (-TAU * cutoff / f64::from(rate)).exp(),
            state: 0.0,
        }
    }

    /// Whatever of `input` a low pass would not have kept, which is the high pass of it.
    fn pass(&mut self, input: f64) -> f64 {
        self.state += self.alpha * (input - self.state);
        input - self.state
    }
}

/// Builds `seconds` of samples. The closure is handed `t`, the time in seconds, and `u`, the
/// progress through the sound in `[0, 1)`: pitch wants the first, envelopes want the second.
fn render(seconds: f64, sample: impl FnMut(f64, f64) -> f64) -> Vec<f64> {
    render_at(RATE, seconds, sample)
}

/// The same at a rate of its own, for the beds.
fn render_at(rate: u32, seconds: f64, mut sample: impl FnMut(f64, f64) -> f64) -> Vec<f64> {
    let hz = f64::from(rate);
    let count = (hz * seconds) as usize;
    (0..count)
        .map(|i| sample(i as f64 / hz, i as f64 / count as f64))
        .collect()
}

/// The phase of a sine whose pitch slides from `start` to `end` over `seconds`.
///
/// Past `seconds` the pitch holds at `end` rather than carrying on down through zero into
/// negative frequencies, so a sweep shorter than the sound around it - a crack, a thump - can be
/// written without leaving an aliasing tail behind.
fn sweep(t: f64, start: f64, end: f64, seconds: f64) -> f64 {
    let k = (end - start) / seconds;
    if t <= seconds {
        TAU * (start * t + 0.5 * k * t * t)
    } else {
        TAU * (start * seconds + 0.5 * k * seconds * seconds + end * (t - seconds))
    }
}

/// A plain sine at `hz`, sampled at time `t`.
fn tone(t: f64, hz: f64) -> f64 {
    (t * TAU * hz).sin()
}

/// How many harmonics a wave at `hz` may sum. Two limits: nothing near Nyquist, so the sum does
/// not alias, and a hard cap, because a klaxon with forty harmonics is a fizz and not a warning.
fn harmonics(hz: f64) -> u32 {
    ((RATE_HZ * 0.45 / hz.max(1.0)) as u32).clamp(1, 24)
}

/// A band-limited sawtooth: every harmonic, summed by hand rather than sampled off an ideal
/// ramp, which would alias.
fn saw(phase: f64, hz: f64) -> f64 {
    (1..=harmonics(hz))
        .map(|k| (phase * f64::from(k)).sin() / f64::from(k))
        .sum()
}

/// A band-limited square: the odd harmonics only, summed the same way.
fn square(phase: f64, hz: f64) -> f64 {
    (1..=harmonics(hz))
        .step_by(2)
        .map(|k| (phase * f64::from(k)).sin() / f64::from(k))
        .sum()
}

/// An exponential fall of `rate` per unit of `x`. Pass the progress `u` for a whole-sound fade,
/// or a note's own age in seconds for one note of a figure.
fn decay(x: f64, rate: f64) -> f64 {
    (-x * rate).exp()
}

/// A fade in that reaches full at `1 / rate`. Short attacks are what keep a sound from clicking.
fn ramp(x: f64, rate: f64) -> f64 {
    (x * rate).min(1.0)
}

/// A half sine across the whole sound: in and out again, for anything that swells.
fn arch(u: f64) -> f64 {
    (PI * u).sin()
}

/// A bump centred on `centre`, `1 / width` wide, for picking one moment out of a sound: the two
/// clacks of a reload, the puff of a mortar.
fn blip(u: f64, centre: f64, width: f64) -> f64 {
    (-((u - centre) * width).powi(2)).exp()
}

/// Notes struck one after another, `step` apart, each fading on its own clock: the arpeggio the
/// jingles are made of.
fn chord(notes: &[f64], seconds: f64, step: f64) -> Vec<f64> {
    figure(seconds, notes, step, 8.0, |local, hz, _| {
        tone(local, hz) * decay(local, 3.0)
    })
}

/// The same run of notes with the voice left to the caller, so a chime, a jingle and a fanfare
/// share the timing and differ only in timbre. `voice` is handed a note's age in seconds, its
/// pitch and its index; `tail` fades the whole figure out, so no file ends mid-ring.
fn figure(
    seconds: f64,
    notes: &[f64],
    step: f64,
    tail: f64,
    voice: impl Fn(f64, f64, usize) -> f64,
) -> Vec<f64> {
    render(seconds, |t, u| {
        let mut total = 0.0;
        for (index, &pitch) in notes.iter().enumerate() {
            let local = t - index as f64 * step;
            if local >= 0.0 {
                total += voice(local, pitch, index);
            }
        }
        total * ramp(1.0 - u, tail)
    })
}

// --- Loops ----------------------------------------------------------------------------------

/// How long every ambience bed is. Long enough that the ear stops hearing it come round, short
/// enough that eight of them are a few megabytes rather than a few tens: see [`BED_RATE`].
const BED_SECONDS: f64 = 8.0;

/// A loop of [`BED_SECONDS`] that can be played end to end for ever without a click at the seam.
///
/// The body is asked for three quarters of a second more than the loop needs, and that overhang
/// is folded back over the opening. What the seam then joins is one continuous stretch of the
/// render - the loop's last sample and the sample the body produced straight after it - so
/// there is nothing there to click, which is the one thing a filtered noise's own history
/// cannot be talked into by fading it to zero and back.
///
/// The fold is weighted by the cosine law rather than summing to one: the two stretches are
/// uncorrelated noise, so half and half would be three decibels down through the middle of the
/// fade and a loop would come round with a dip in it.
///
/// The obvious cheaper trick - cross-fading the render against *itself* half a loop out of
/// phase - is not used, and it is worth saying why, because it looks right and is not: the
/// weights at `i` and at `i + half` are each other's, so the two terms swap and the second half
/// of the result comes out sample for sample identical to the first. That is a four-second loop
/// in an eight-second file, and the ear finds it in about two passes.
fn seamless(body: impl FnMut(f64, f64) -> f64) -> Vec<f64> {
    const FOLD: f64 = 0.75;
    let raw = render_at(BED_RATE, BED_SECONDS + FOLD, body);
    let count = (f64::from(BED_RATE) * BED_SECONDS) as usize;
    let fold = (f64::from(BED_RATE) * FOLD) as usize;
    (0..count)
        .map(|i| {
            if i >= fold {
                return raw[i];
            }
            let angle = i as f64 / fold as f64 * FRAC_PI_2;
            raw[i] * angle.sin() + raw[count + i] * angle.cos()
        })
        .collect()
}

/// Shapes a loop with an envelope of its own, given the time in seconds.
///
/// The envelope belongs out here and not inside [`seamless`]'s body, because the fold puts two
/// moments four seconds apart on top of each other: a swell written in the body would arrive
/// twice, at odds with itself. Anything periodic in [`BED_SECONDS`] applied afterwards leaves
/// the loop as seamless as it found it, which is what a wind's breath, a fan's beat and a
/// suit's breathing all are.
fn shaped(samples: Vec<f64>, envelope: impl Fn(f64) -> f64) -> Vec<f64> {
    let hz = f64::from(BED_RATE);
    samples
        .into_iter()
        .enumerate()
        .map(|(i, sample)| sample * envelope(i as f64 / hz))
        .collect()
}

/// A voice struck at each of `times` and wrapped round the end of the loop.
///
/// The age handed to `voice` is the time since the last strike *modulo* the loop, so a drip at
/// seven and a half seconds rings on into the first half second of the next time round rather
/// than being cut off at the end of the file. The voice has to start at silence and be done
/// inside a loop for that to hold, which every voice below is.
fn struck(times: &[f64], voice: impl Fn(f64) -> f64) -> Vec<f64> {
    render_at(BED_RATE, BED_SECONDS, |t, _| {
        times
            .iter()
            .map(|&when| voice((t - when).rem_euclid(BED_SECONDS)))
            .sum()
    })
}

/// A sine whose pitch fits a whole number of cycles into the loop, so it meets itself at the
/// seam. `cycles` per loop; the pitch is that over [`BED_SECONDS`].
fn cycling(t: f64, cycles: f64) -> f64 {
    (t * TAU * cycles / BED_SECONDS).sin()
}

/// Two loops summed. The beds are written as a noise texture and whatever is periodic over it.
fn over(under: Vec<f64>, above: Vec<f64>) -> Vec<f64> {
    under.iter().zip(&above).map(|(a, b)| a + b).collect()
}

// --- Writing --------------------------------------------------------------------------------

/// One finished sound: the file it becomes, the peak it is normalised to, and its samples.
#[derive(Debug)]
struct Sound {
    name: &'static str,
    gain: f64,
    /// Frames a second: [`RATE`] for an effect, [`BED_RATE`] for an ambience loop.
    rate: u32,
    samples: Vec<f64>,
}

/// The sounds as they are made. It exists so that every entry of [`every_sound`] is one call
/// and the list below reads as a table.
#[derive(Debug, Default)]
struct Bank(Vec<Sound>);

impl Bank {
    /// Renders `secs` of `body` and files it under `name`, to be normalised to `gain`.
    fn add(&mut self, name: &'static str, gain: f64, secs: f64, body: impl FnMut(f64, f64) -> f64) {
        self.put(name, gain, render(secs, body));
    }

    /// The same for samples already rendered: the note figures, which build their own.
    fn put(&mut self, name: &'static str, gain: f64, samples: Vec<f64>) {
        self.0.push(Sound {
            name,
            gain,
            rate: RATE,
            samples,
        });
    }

    /// An ambience bed, already rendered by [`seamless`] and its friends at [`BED_RATE`].
    fn bed(&mut self, name: &'static str, gain: f64, samples: Vec<f64>) {
        self.0.push(Sound {
            name,
            gain,
            rate: BED_RATE,
            samples,
        });
    }
}

/// Peak-normalises to `gain` and writes a 16-bit mono RIFF/WAVE by hand. Normalising per sound
/// rather than trusting the synthesis is what keeps the set balanced: the formulas below sum
/// however many partials they like and the peak still lands where the mix wants it.
fn write_wav(path: &Path, samples: &[f64], gain: f64, rate: u32) {
    let peak = samples.iter().fold(1e-6_f64, |peak, s| peak.max(s.abs()));
    let scale = gain / peak;
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // the chunk's own length
    bytes.extend_from_slice(&1u16.to_le_bytes()); // uncompressed PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes()); // bytes a second
    bytes.extend_from_slice(&2u16.to_le_bytes()); // bytes a frame
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits a sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample * scale).clamp(-1.0, 1.0) * 32767.0;
        bytes.extend_from_slice(&(value as i16).to_le_bytes());
    }
    std::fs::write(path, bytes)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
}

/// Writes every sound effect as `<assets>/sounds/<name>.wav`. Returns how many were written.
pub fn write_all(assets: &Path) -> usize {
    let dir = assets.join("sounds");
    std::fs::create_dir_all(&dir)
        .unwrap_or_else(|error| panic!("cannot make {}: {error}", dir.display()));
    let sounds = every_sound();
    for sound in &sounds {
        let path = dir.join(format!("{}.wav", sound.name));
        write_wav(&path, &sound.samples, sound.gain, sound.rate);
    }
    sounds.len()
}

// --- The sounds -----------------------------------------------------------------------------

/// Every sound in the game, in one list: its file's name, the peak it is normalised to, its
/// length in seconds and the formula that makes it. The seeds are arbitrary and only there to
/// keep two noisy sounds from being the same noise twice.
fn every_sound() -> Vec<Sound> {
    let mut bank = Bank::default();

    // The player's weapons, and what they hit.
    let mut n = Noise::new(1, 5000.0);
    bank.add("carbine", 0.9, 0.16, |t, u| {
        (sweep(t, 900.0, 180.0, 0.16).sin() * 0.7 + n.tick() * 0.8) * decay(u, 7.0)
    });
    let mut n = Noise::new(2, 2600.0);
    bank.add("scatter", 0.9, 0.4, |t, u| {
        (sweep(t, 220.0, 50.0, 0.4).sin() * 0.9 + n.tick() * 1.4) * decay(u, 6.0)
    });
    let mut n = Noise::new(3, 8000.0);
    bank.add("lance", 0.9, 0.7, |t, u| {
        (sweep(t, 2400.0, 120.0, 0.7).sin() * 0.6
            + sweep(t, 1207.0, 60.0, 0.7).sin() * 0.5
            + n.tick() * 0.3)
            * decay(u, 4.0)
    });
    bank.add("bolt", 0.9, 0.22, |t, u| {
        sweep(t, 520.0, 1400.0, 0.22).sin() * decay(u, 5.0) * (0.6 + 0.4 * (t * 190.0).sin())
    });
    let mut n = Noise::new(4, 9000.0);
    bank.add("hit", 0.6, 0.07, |t, u| {
        (n.tick() + tone(t, 1800.0) * 0.5) * decay(u, 8.0)
    });
    let mut n = Noise::new(5, 3000.0);
    bank.add("kill", 0.9, 0.35, |t, u| {
        (sweep(t, 700.0, 90.0, 0.35).sin() + n.tick() * 0.9) * decay(u, 5.0)
    });
    let mut n = Noise::new(6, 900.0);
    bank.add("boom", 0.9, 1.0, |t, u| {
        (n.tick() * 2.2 + sweep(t, 110.0, 28.0, 1.0).sin() * 1.2) * decay(u, 4.5)
    });
    bank.add("pickup", 0.9, 0.28, |t, u| {
        let hz = if u < 0.45 { 660.0 } else { 990.0 };
        (tone(t, hz) + 0.3 * tone(t, 1980.0)) * decay(u, 3.0) * ramp(u, 40.0)
    });
    let mut n = Noise::new(7, 700.0);
    bank.add("door", 0.9, 0.9, |t, u| {
        (n.tick() * 1.5 + sweep(t, 70.0, 140.0, 0.9).sin() * 0.8) * arch(u).powf(0.6)
    });
    let mut n = Noise::new(8, 1500.0);
    bank.add("hurt", 0.9, 0.25, |t, u| {
        (sweep(t, 300.0, 110.0, 0.25).sin() + n.tick() * 0.8) * decay(u, 5.0)
    });
    let mut n = Noise::new(9, 6000.0);
    bank.add("shield", 0.9, 0.45, |t, u| {
        (sweep(t, 1800.0, 260.0, 0.45).sin() * 0.8 + n.tick() * 0.5) * decay(u, 4.0)
    });

    // The menus, the heads-up display and the jingles that end a run.
    bank.add("click", 0.5, 0.05, |t, u| tone(t, 1300.0) * decay(u, 6.0));
    bank.add("hover", 0.25, 0.03, |t, u| tone(t, 2100.0) * decay(u, 5.0));
    let mut n = Noise::new(10, 4000.0);
    bank.add("reload", 0.6, 0.4, |t, u| {
        n.tick() * (blip(u, 0.15, 22.0) + blip(u, 0.75, 22.0))
            + tone(t, 320.0) * 0.4 * blip(u, 0.75, 16.0)
    });
    bank.add("empty", 0.5, 0.06, |t, u| tone(t, 240.0) * decay(u, 7.0));
    bank.add("beep", 0.5, 0.09, |t, u| {
        tone(t, 1760.0) * ramp(u, 30.0) * ramp(1.0 - u, 30.0)
    });
    bank.put(
        "checkpoint",
        0.6,
        chord(&[523.25, 659.25, 783.99], 0.9, 0.11),
    );
    bank.put(
        "win",
        0.7,
        chord(&[392.0, 523.25, 659.25, 783.99, 1046.5], 2.0, 0.16),
    );
    bank.put(
        "lose",
        0.7,
        chord(&[392.0, 311.13, 261.63, 196.0], 1.8, 0.22),
    );
    let mut n = Noise::new(11, 500.0);
    bank.add("warden", 0.9, 1.6, |t, u| {
        (sweep(t, 55.0, 38.0, 1.6).sin() * (1.0 + 0.5 * (t * 40.0).sin()) + n.tick() * 0.8)
            * arch(u)
    });

    // Moving about, and the things a player does besides shooting.
    let mut n = Noise::new(12, 1100.0);
    bank.add("step", 0.45, 0.09, |t, u| {
        (n.tick() * 1.6 + sweep(t, 140.0, 70.0, 0.09).sin() * 0.7) * decay(u, 7.0) * ramp(u, 60.0)
    });
    let mut n = Noise::new(13, 800.0);
    bank.add("land", 0.6, 0.22, |t, u| {
        (n.tick() * 1.8 + sweep(t, 120.0, 45.0, 0.22).sin()) * decay(u, 6.0)
    });
    let mut n = Noise::new(14, 3200.0);
    bank.add("dash", 0.55, 0.3, |t, u| {
        n.tick() * 1.3 * arch(u).powf(1.5) + sweep(t, 300.0, 900.0, 0.3).sin() * 0.25 * (1.0 - u)
    });
    let mut n = Noise::new(15, 2400.0);
    bank.add("melee", 0.6, 0.2, |t, u| {
        n.tick() * arch(ramp(u, 1.6)).powi(2)
            + sweep(t, 500.0, 160.0, 0.2).sin() * 0.3 * decay(u, 4.0)
    });
    bank.add("crit", 0.5, 0.16, |t, u| {
        (tone(t, 2640.0) + 0.6 * tone(t, 3960.0)) * decay(u, 6.0) * ramp(u, 80.0)
    });
    bank.add("recharge", 0.4, 0.6, |t, u| {
        sweep(t, 260.0, 880.0, 0.6).sin() * arch(u) * (0.7 + 0.3 * (t * 60.0).sin())
    });
    bank.add("scrap", 0.45, 0.14, |t, u| {
        (tone(t, 1320.0) + 0.4 * tone(t, 1980.0)) * decay(u, 5.0) * ramp(u, 50.0)
    });
    bank.add("chain", 0.4, 0.2, |t, u| {
        let hz = if u < 0.5 { 880.0 } else { 1174.66 };
        tone(t, hz) * decay(u, 3.0) * ramp(u, 50.0)
    });

    // The enemies of the ten levels: mite swarms, lancers that snipe from the dark, mortars,
    // cloaked stalkers, and aegis drones that soak a shot and shrug it off.
    let mut n = Noise::new(20, 4500.0);
    bank.add("mite", 0.5, 0.25, |t, u| {
        // Vibrato deep enough to read as an insect, tremolo fast enough to read as wings.
        let phase = TAU * 380.0 * t + 0.5 * (TAU * 24.0 * t).sin();
        let wings = 0.45 + 0.55 * (TAU * 58.0 * t).sin();
        (saw(phase, 380.0) * 0.8 + square(phase, 380.0) * 0.4 + n.tick() * 0.15)
            * wings
            * ramp(u, 25.0)
            * ramp(1.0 - u, 12.0)
    });
    bank.add("lancer_charge", 0.55, 0.9, |t, u| {
        // The tremolo speeds up as the whine rises, so the tell gets more urgent and not merely
        // higher. Its rate is a sweep too, which is what keeps the wobble's phase continuous.
        let depth = 0.15 + 0.6 * u;
        let tremolo = 1.0 - depth + depth * (0.5 + 0.5 * sweep(t, 8.0, 46.0, 0.9).sin());
        (sweep(t, 400.0, 3200.0, 0.9).sin() + 0.25 * sweep(t, 800.0, 6400.0, 0.9).sin())
            * tremolo
            * (0.3 + 0.7 * u)
            * ramp(u, 8.0)
            * ramp(1.0 - u, 20.0)
    });
    let mut n = Noise::new(21, 9000.0);
    bank.add("lancer_fire", 0.85, 0.3, |t, u| {
        n.tick() * 1.4 * decay(u, 26.0) + sweep(t, 2800.0, 180.0, 0.09).sin() * 0.9 * decay(u, 22.0)
    });
    let mut n = Noise::new(22, 1800.0);
    bank.add("mortar_launch", 0.8, 0.35, |t, u| {
        (sweep(t, 150.0, 45.0, 0.12).sin() * 1.2 * decay(u, 9.0) + n.tick() * blip(u, 0.1, 9.0))
            * ramp(u, 120.0)
    });
    bank.add("mortar_whistle", 0.6, 0.9, |t, u| {
        // Quiet and high to start, loud and low by the end: the shell is coming down on you.
        (sweep(t, 1800.0, 500.0, 0.9).sin() + 0.25 * sweep(t, 3600.0, 1000.0, 0.9).sin())
            * (0.12 + 0.88 * u * u)
            * (0.92 + 0.08 * (TAU * 6.0 * t).sin())
            * ramp(u, 12.0)
            * ramp(1.0 - u, 25.0)
    });
    let mut n = Noise::new(23, 7000.0);
    bank.add("stalker_decloak", 0.5, 0.5, |t, u| {
        // Ring modulation: a sweep times two fixed tones makes sums and differences that
        // belong to no scale, which is the eerie part.
        let carrier = sweep(t, 700.0, 2600.0, 0.5).sin();
        (carrier * tone(t, 173.0) + 0.35 * carrier * tone(t, 311.0) + n.tick() * 0.2)
            * arch(u).powf(0.7)
    });
    let mut n = Noise::new(24, 7500.0);
    bank.add("stalker_slash", 0.6, 0.22, |t, u| {
        n.tick() * arch(ramp(u, 1.4)).powi(2)
            + sweep(t, 1400.0, 420.0, 0.22).sin() * 0.25 * decay(u, 6.0)
    });
    bank.add("aegis_deflect", 0.55, 0.2, |t, u| {
        // The partials of a struck metal bar, no whole multiples of anything: a harmonic
        // stack would read as a bell, and these read as armour.
        [
            (1.0, 1.0, 5.0),
            (2.76, 0.6, 7.0),
            (5.4, 0.35, 9.0),
            (8.93, 0.2, 12.0),
        ]
        .iter()
        .map(|&(ratio, level, fall)| tone(t, 1150.0 * ratio) * level * decay(u, fall))
        .sum::<f64>()
            * ramp(u, 200.0)
    });

    // Objectives: what a level tells the player about its own progress.
    bank.put(
        "item",
        0.6,
        figure(
            0.35,
            &[1046.5, 1318.5, 1568.0],
            0.07,
            12.0,
            |local, hz, _| {
                (tone(local, hz) + 0.35 * tone(local, hz * 2.0))
                    * decay(local, 9.0)
                    * ramp(local, 400.0)
            },
        ),
    );
    bank.put(
        "objective",
        0.65,
        figure(
            0.9,
            &[523.25, 698.46, 880.0, 1046.5],
            0.13,
            6.0,
            |local, hz, index| {
                // The last note is left to ring, which is what makes four notes a statement.
                let fall = if index == 3 { 2.2 } else { 5.5 };
                (tone(local, hz) + 0.4 * tone(local, hz * 2.0) + 0.15 * tone(local, hz * 3.0))
                    * decay(local, fall)
                    * ramp(local, 300.0)
            },
        ),
    );
    bank.add("console_tick", 0.3, 0.06, |t, u| {
        (tone(t, 2400.0) + 0.3 * tone(t, 4800.0)) * arch(u)
    });
    bank.add("console_done", 0.55, 0.5, |t, u| {
        // Two notes on their own clocks, not one changing pitch, so the rise has no click.
        let low = tone(t, 587.33) * decay(t, 7.0);
        let high = if t > 0.16 {
            (tone(t - 0.16, 880.0) + 0.3 * tone(t - 0.16, 1760.0)) * decay(t - 0.16, 4.0)
        } else {
            0.0
        };
        (low + high) * ramp(u, 60.0) * ramp(1.0 - u, 12.0)
    });
    let mut phase = 0.0;
    bank.add("alarm", 0.6, 1.0, |t, u| {
        // The phase carries across the note change, so the klaxon steps in pitch without a
        // pop, and `square` stops short of Nyquist, so it warns rather than hurts.
        let hz = if (t * 4.0) as i64 % 2 == 0 {
            440.0
        } else {
            587.33
        };
        phase += TAU * hz / RATE_HZ;
        square(phase, hz) * ramp(u, 25.0) * ramp(1.0 - u, 25.0)
    });
    bank.add("countdown", 0.55, 0.12, |t, u| {
        (tone(t, 1480.0) + 0.4 * tone(t, 2960.0)) * ramp(u, 40.0) * ramp(1.0 - u, 15.0)
    });
    bank.add("wave", 0.7, 1.2, |t, u| {
        // A horn call: a low saw and its fifth, swelling. The slow attack is the point - it is
        // the second the player gets to turn around in.
        (saw(TAU * 110.0 * t, 110.0) + 0.5 * saw(TAU * 165.0 * t + 0.7, 165.0))
            * ramp(u, 2.2)
            * ramp(1.0 - u, 6.0)
            * (0.9 + 0.1 * (TAU * 4.5 * t).sin())
    });

    // Getting about the ten levels: the vacuum ones, the snow ones, the rock ones.
    let mut n = Noise::new(25, 6000.0);
    let mut high = HighPass::new(400.0);
    bank.add("thruster", 0.45, 0.3, |_, u| {
        high.pass(n.tick()) * ramp(u, 50.0) * decay(u, 6.0)
    });
    let mut n = Noise::new(26, 900.0);
    bank.add("step_snow", 0.4, 0.12, |t, u| {
        // The slow ripple over the noise is the crunch: snow gives way in grains, not at once.
        n.tick() * (0.6 + 0.4 * (TAU * 90.0 * t).sin()) * decay(u, 6.0) * ramp(u, 50.0)
    });
    let mut n = Noise::new(27, 6000.0);
    bank.add("step_rock", 0.5, 0.09, |t, u| {
        (n.tick() * 1.6 + sweep(t, 260.0, 120.0, 0.09).sin() * 0.5) * decay(u, 11.0) * ramp(u, 80.0)
    });
    bank.add("jump_pad", 0.6, 0.4, |t, u| {
        // The wobble is on the phase and not the level, so the pad springs rather than throbs.
        ((sweep(t, 200.0, 1400.0, 0.4) + 0.9 * (TAU * 17.0 * t).sin()).sin()
            + 0.3 * sweep(t, 400.0, 2800.0, 0.4).sin())
            * ramp(u, 40.0)
            * decay(u, 3.0)
    });

    // Hazards, and the thing waiting at the end of the tenth level.
    let mut fine = Noise::new(28, 13000.0);
    let mut slow = Noise::new(29, 120.0);
    let mut high = HighPass::new(2000.0);
    bank.add("burn", 0.5, 0.4, |_, u| {
        // Bright noise gated by a second, far slower noise: that uneven gating is a sizzle,
        // where an even hiss would be a thruster.
        high.pass(fine.tick())
            * (0.5 + 2.5 * slow.tick().abs())
            * ramp(u, 30.0)
            * ramp(1.0 - u, 8.0)
    });
    let mut n = Noise::new(30, 300.0);
    bank.add("boss_charge", 0.8, 1.4, |t, u| {
        (n.tick() * 1.5 * (0.2 + 0.8 * u)
            + sweep(t, 40.0, 190.0, 1.4).sin()
            + sweep(t, 80.0, 380.0, 1.4).sin() * 0.5 * u)
            * (0.25 + 0.75 * u * u)
            * ramp(1.0 - u, 14.0)
    });
    let mut n = Noise::new(31, 4000.0);
    bank.add("boss_beam", 0.7, 1.0, |t, u| {
        // Two saws five hertz apart: the beating between them is the harshness.
        (saw(TAU * 146.0 * t, 146.0) + 0.9 * saw(TAU * 151.0 * t + 1.1, 151.0) + n.tick() * 0.5)
            * ramp(u, 30.0)
            * ramp(1.0 - u, 20.0)
    });
    let mut n = Noise::new(32, 400.0);
    bank.add("boss_roar", 0.85, 1.6, |t, u| {
        // The warden's growl an octave down, with a mid tone wandering over it. The wander
        // reads as a mouth changing shape, which is what makes a rumble a roar.
        let growl = sweep(t, 46.0, 30.0, 1.6).sin() * (1.0 + 0.5 * (t * 52.0).sin());
        let formant = (TAU * 300.0 * t + 1.4 * (TAU * 2.2 * t).sin()).sin();
        (growl * (0.7 + 0.5 * formant) + n.tick() * 0.9) * arch(u).powf(0.5)
    });

    // Between levels.
    let fanfare = figure(
        2.2,
        &[392.0, 523.25, 587.33, 659.25, 783.99, 1046.5],
        0.16,
        4.0,
        |local, hz, _| {
            (tone(local, hz) + 0.5 * tone(local, hz * 2.0) + 0.22 * tone(local, hz * 3.0))
                * decay(local, 4.5)
                * ramp(local, 300.0)
        },
    );
    // The chord lands under the last note of the run and is left to ring out the rest of it.
    let held = render(2.2, |t, _| {
        if t < 0.8 {
            return 0.0;
        }
        let local = t - 0.8;
        let voices: f64 = [523.25, 659.25, 783.99, 1046.5]
            .iter()
            .map(|&hz| tone(local, hz))
            .sum();
        voices * 0.5 * decay(local, 1.1) * ramp(local, 200.0)
    });
    let both = fanfare.iter().zip(&held).map(|(a, b)| a + b).collect();
    bank.put("level_complete", 0.75, both);
    bank.add("briefing", 0.35, 0.15, |t, u| {
        let first = tone(t, 1200.0) * decay(t, 40.0) * ramp(t, 500.0);
        let second = if t > 0.07 {
            tone(t - 0.07, 1600.0) * decay(t - 0.07, 40.0) * ramp(t - 0.07, 500.0)
        } else {
            0.0
        };
        (first + second) * ramp(1.0 - u, 30.0)
    });

    // The weather's own. The engine delays a one-shot by how far the bolt was and quietens it
    // with the distance, so what is written here is the strike from underneath it: a crack with
    // a hard front, a thump under that, and a rumble that goes on rolling for the rest of it.
    let mut front = Noise::new(60, 6000.0);
    let mut roll = Noise::new(61, 140.0);
    let mut wander = Noise::new(62, 1.5);
    bank.add("thunder", 0.95, 3.0, |t, u| {
        let crack = front.tick() * decay(t, 26.0) * ramp(t, 900.0);
        // The wander is what makes a rumble roll rather than fade: a noise so slow it is an
        // envelope, opening and closing over the bottom two octaves.
        let rumble =
            roll.tick() * 7.0 * ramp(t, 5.0) * decay(t, 1.15) * (0.5 + 1.8 * wander.tick().abs());
        let thump = sweep(t, 55.0, 24.0, 0.7).sin() * decay(t, 3.0) * ramp(t, 240.0) * 0.9;
        (crack * 0.8 + rumble + thump) * ramp(1.0 - u, 12.0)
    });

    // The ambience beds: eight loops a level plays under everything else, faded up and down by
    // the weather or by where the player is. Every one of them is a noise texture through
    // `seamless` and, where it needs one, something periodic laid over it.

    // Wind: a body of moving air, a band of it whistling past an edge, and a swell three times
    // a loop, which is what keeps it from being a hiss.
    let mut body = Noise::at(BED_RATE, 70, 260.0);
    let mut band = Noise::at(BED_RATE, 71, 1600.0);
    let mut edge = HighPass::at(BED_RATE, 600.0);
    let wind = seamless(|_, _| body.tick() * 3.0 + edge.pass(band.tick()) * 1.6);
    bank.bed(
        "wind_bed",
        0.9,
        shaped(wind, |t| 0.62 + 0.38 * cycling(t, 3.0)),
    );

    // Snow: the same wind with a hiss over it. Falling snow is almost nothing from inside it,
    // so the hiss is thin and the air under it carries the level.
    let mut hiss = Noise::at(BED_RATE, 72, 9000.0);
    let mut top = HighPass::at(BED_RATE, 2600.0);
    let mut under = Noise::at(BED_RATE, 73, 300.0);
    let snow = seamless(|_, _| top.pass(hiss.tick()) * 0.9 + under.tick() * 2.6);
    bank.bed(
        "snow_bed",
        0.85,
        shaped(snow, |t| 0.72 + 0.28 * cycling(t, 2.0)),
    );

    // Dust: wind with the plain in it. The grit is a band above the air gated by a noise slow
    // enough to be an envelope, so grains arrive in handfuls rather than as an even rattle.
    let mut air = Noise::at(BED_RATE, 74, 420.0);
    let mut grit = Noise::at(BED_RATE, 75, 5000.0);
    let mut sharp = HighPass::at(BED_RATE, 1400.0);
    let mut handful = Noise::at(BED_RATE, 76, 26.0);
    let dust = seamless(|_, _| {
        air.tick() * 2.8 + sharp.pass(grit.tick()) * (0.25 + 6.0 * handful.tick().abs())
    });
    bank.bed(
        "dust_bed",
        0.9,
        shaped(dust, |t| 0.6 + 0.4 * cycling(t, 3.0)),
    );

    // A ship's interior: mains hum and its harmonics over a floor of moving air. Two of the
    // partials sit a quarter of a hertz apart, so the pair beats twice a loop - the slow throb
    // every room with a generator in it has, and something the ear can hold a loop by without
    // hearing where it joins.
    let mut ducts = Noise::at(BED_RATE, 77, 900.0);
    let floor = seamless(|_, _| ducts.tick() * 0.9);
    let mains = render_at(BED_RATE, BED_SECONDS, |t, _| {
        cycling(t, 400.0)
            + cycling(t, 402.0) * 0.8
            + cycling(t, 800.0) * 0.35
            + cycling(t, 1200.0) * 0.18
    });
    bank.bed("hum_bed", 0.8, over(floor, mains));

    // A suit in a wreck with no air round it: the player's own breathing, close and band
    // limited the way a helmet mic is, and a hum off the suit itself. Two breaths a loop.
    let mut lungs = Noise::at(BED_RATE, 78, 2200.0);
    let mut throat = HighPass::at(BED_RATE, 260.0);
    let breath = seamless(|_, _| throat.pass(lungs.tick()) * 2.0);
    let breathing = shaped(breath, |t| {
        let phase = (t / 4.0).fract();
        let inhale = (-((phase - 0.18) * 7.0).powi(2)).exp();
        let exhale = (-((phase - 0.58) * 5.0).powi(2)).exp();
        0.05 + inhale * 0.9 + exhale
    });
    let suit = render_at(BED_RATE, BED_SECONDS, |t, _| {
        cycling(t, 500.0) * 0.5 + cycling(t, 1001.0) * 0.12
    });
    bank.bed("space_bed", 0.8, over(breathing, suit));

    // A foundry: the roar of what is burning, and the crackle off it. The crackle's gate is
    // clipped rather than scaled, so most of the time there is none and then there is a burst.
    let mut roar = Noise::at(BED_RATE, 79, 240.0);
    let mut spit = Noise::at(BED_RATE, 80, 7000.0);
    let mut bright = HighPass::at(BED_RATE, 1800.0);
    let mut spark = Noise::at(BED_RATE, 81, 45.0);
    let fire = seamless(|_, _| {
        let crackle = bright.pass(spit.tick());
        let gate = (spark.tick().abs() * 9.0 - 1.4).max(0.0);
        roar.tick() * 4.0 + crackle * gate
    });
    bank.bed(
        "lava_bed",
        0.9,
        shaped(fire, |t| 0.75 + 0.25 * cycling(t, 2.0)),
    );

    // A biodome: a fan turning somewhere above, something alive in the planting, and water off
    // the glass. The drips are struck at six times in the loop and wrapped round its end, so
    // the last one rings on into the start rather than being cut in half by it.
    let mut fan = Noise::at(BED_RATE, 82, 700.0);
    let mut room = Noise::at(BED_RATE, 83, 3000.0);
    let moving = seamless(|_, _| fan.tick() * 2.2 + room.tick() * 0.25);
    let blades = shaped(moving, |t| 0.82 + 0.18 * cycling(t, 56.0));
    let insects = render_at(BED_RATE, BED_SECONDS, |t, _| {
        // A trill at twenty-eight hertz inside a phrase that comes round every second and a
        // third: cubed and to the sixth, so both are gaps with an event in rather than a wobble.
        let trill = (0.5 + 0.5 * cycling(t, 224.0)).powi(3);
        let phrase = (0.5 + 0.5 * cycling(t, 6.0)).powi(6);
        cycling(t, 33_600.0) * trill * phrase * 0.22
    });
    let drips = struck(&[0.7, 2.35, 3.1, 5.4, 6.05, 7.6], |age| {
        sweep(age, 1700.0, 900.0, 0.08).sin() * decay(age, 22.0) * ramp(age, 900.0) * 0.6
    });
    bank.bed("biodome_bed", 0.75, over(over(blades, insects), drips));

    // The nexus: a drone off something enormous and unhurried, two saws a quarter of a hertz
    // apart with a fifth over them, a sheen of air, and a pulse every two seconds that is the
    // only thing in the level that keeps time.
    let mut breeze = Noise::at(BED_RATE, 84, 5000.0);
    let mut airy = HighPass::at(BED_RATE, 2200.0);
    let sheen = seamless(|_, _| airy.pass(breeze.tick()) * 0.5);
    let drone = render_at(BED_RATE, BED_SECONDS, |t, _| {
        saw(t * TAU * 36.75, 36.75) * 0.5
            + saw(t * TAU * 37.0 + 1.3, 37.0) * 0.45
            + saw(t * TAU * 55.125 + 0.4, 55.125) * 0.16
    });
    let pulse = struck(&[0.0, 2.0, 4.0, 6.0], |age| {
        sweep(age, 220.0, 55.0, 0.25).sin() * decay(age, 6.0) * ramp(age, 120.0) * 0.55
    });
    bank.bed("nexus_bed", 0.8, over(over(sheen, drone), pulse));

    bank.0
}

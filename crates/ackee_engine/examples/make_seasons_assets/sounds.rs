//! Every sound the sample makes, written as samples rather than downloaded: four footsteps,
//! a thunderclap, and the rain, wind and snow beds the day loops.
//!
//! All of it is filtered noise, which is what rain, wind, a clap and a foot on a plank all are.
//! The only thing that changes between them is the filter and the envelope, so there is one
//! noise source and one one-pole low-pass here and everything else is numbers:
//!
//! * a **footstep** is a burst a tenth of a second long with a fast attack and an exponential
//!   decay, brightened for wood and dulled for sand;
//! * **thunder** is the same burst three seconds long, with a crack at the front and a rumble
//!   that keeps rolling;
//! * a **bed** is noise with no envelope at all, cross-faded into itself at the half-way mark
//!   so that the end meets the start and the loop has no seam.
//!
//! The noise is a fixed-seed LCG, so every run writes the same bytes.

use std::collections::BTreeMap;

/// Every wav is written at this rate.
pub const RATE: u32 = 44_100;

/// The sounds, by the path each takes inside the asset directory.
pub fn build() -> BTreeMap<String, Vec<f32>> {
    let mut out = BTreeMap::new();
    // The four grounds the walk crosses. Sand is a thud, grass a brush, the pier's planks a
    // hollow knock and snow a squeak with the bottom taken out of it.
    for (name, seconds, brightness, gain, seed) in [
        ("step_sand", 0.11, 0.12, 0.45, 0x2545_F491_4F6C_DD1D),
        ("step_grass", 0.13, 0.30, 0.40, 0x9E37_79B9_7F4A_7C15),
        ("step_wood", 0.16, 0.55, 0.50, 0xBF58_476D_1CE4_E5B9),
        ("step_snow", 0.14, 0.78, 0.34, 0x94D0_49BB_1331_11EB),
    ] {
        out.insert(
            format!("sounds/{name}.wav"),
            step(seconds, brightness, gain, seed),
        );
    }
    out.insert("sounds/thunder.wav".to_owned(), thunder());
    // The beds. Rain is bright and even; wind is dark and breathes; snow is thinner than the
    // rain, half its level, and wobbles slowly, which is what falling snow sounds like from
    // inside it -- almost nothing, moving.
    out.insert(
        "sounds/rain_bed.wav".to_owned(),
        bed(4.0, 0.42, 0.0, 1.0, 0x1234_5678_9ABC_DEF0),
    );
    out.insert(
        "sounds/wind_bed.wav".to_owned(),
        bed(5.0, 0.035, 0.55, 1.0, 0x0FED_CBA9_8765_4321),
    );
    out.insert(
        "sounds/snow_bed.wav".to_owned(),
        bed(3.0, 0.62, 0.30, 0.5, 0x5EED_1F0D_A7C3_9B11),
    );
    out
}

/// A burst of noise through a one-pole low-pass, with a quick attack and an exponential decay.
/// `brightness` is how much of the raw noise passes: sand keeps the thud, a plank the knock.
fn step(seconds: f32, brightness: f32, gain: f32, seed: u64) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut noise = Noise::new(seed);
    let mut state = 0.0f32;
    (0..count)
        .map(|i| {
            state += (noise.next() - state) * brightness;
            let t = i as f32 / count as f32;
            let envelope = (t * 90.0).min(1.0) * (-9.0 * t).exp();
            state * envelope * gain
        })
        .collect()
}

/// Thunder: a crack and three seconds of rumble after it.
///
/// Two filters rather than one. The crack is the wide-band part and lasts a twentieth of a
/// second; the rumble is the same noise through a filter so slow it only passes the bottom two
/// octaves, and it decays over the whole three seconds. Adding them is what makes a clap sound
/// like it has a distance to it rather than like a drum.
fn thunder() -> Vec<f32> {
    const SECONDS: f32 = 3.0;
    let count = (SECONDS * RATE as f32) as usize;
    let mut noise = Noise::new(0xDEAD_BEEF_CAFE_F00D);
    let (mut crack, mut rumble) = (0.0f32, 0.0f32);
    (0..count)
        .map(|i| {
            let raw = noise.next();
            crack += (raw - crack) * 0.65;
            rumble += (raw - rumble) * 0.012;
            let t = i as f32 / count as f32;
            let attack = (t * 400.0).min(1.0);
            let crack_envelope = attack * (-38.0 * t).exp();
            // The rumble swells a moment after the crack and rolls away.
            let roll = (t * 14.0).min(1.0) * (-2.6 * t).exp();
            (crack * crack_envelope * 0.55 + rumble * roll * 3.4).clamp(-1.0, 1.0)
        })
        .collect()
}

/// How much past the loop a bed is rendered, in seconds, to fold back over its opening.
const FOLD_SECONDS: f32 = 0.75;

/// A seamless bed: `seconds` of filtered noise, rendered three quarters of a second long and
/// the overhang folded over the opening, so the last sample runs on into the first.
///
/// The fold is weighted by the cosine law -- sine up for the opening, cosine down for the
/// overhang -- rather than summing to one: the two stretches are uncorrelated noise, and half
/// and half would be three decibels down through the middle of the fade, a dip the loop would
/// come round to every pass.
///
/// It used to cross-fade the render against *itself* half a loop out of phase, which looks
/// right and is not: the weights at `i` and at `i + half` are each other's, so the two terms
/// swap and the second half of the result comes out sample for sample identical to the first
/// -- a two-second loop in a four-second file, which the ear finds in about two passes. The
/// breath, applied afterwards, hid it on the wind and the snow and not on the rain.
///
/// `brightness` is the low-pass again -- rain passes most of the spectrum, wind almost none --
/// `breath` is how much a slow sine swells and lulls it, which is the difference between wind
/// and a hiss, and `gain` is the level the whole bed is held at once it has been normalized,
/// which is how the snow sits under the other two rather than beside them. The breath is
/// periodic in the loop, so it is laid over the folded noise and leaves the seam as it was.
fn bed(seconds: f32, brightness: f32, breath: f32, gain: f32, seed: u64) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let fold = (FOLD_SECONDS * RATE as f32) as usize;
    let mut noise = Noise::new(seed);
    let mut state = 0.0f32;
    let raw: Vec<f32> = (0..count + fold)
        .map(|_| {
            state += (noise.next() - state) * brightness;
            state
        })
        .collect();
    let folded: Vec<f32> = (0..count)
        .map(|i| {
            if i >= fold {
                return raw[i];
            }
            let angle = i as f32 / fold as f32 * std::f32::consts::FRAC_PI_2;
            raw[i] * angle.sin() + raw[count + i] * angle.cos()
        })
        .collect();
    // The gain each filter settles at differs by two orders of magnitude between rain and
    // wind, so normalize by what came out rather than by what went in.
    let peak = folded.iter().fold(1e-6f32, |a, &b| a.max(b.abs()));
    folded
        .iter()
        .enumerate()
        .map(|(i, &sample)| {
            let t = i as f32 / count as f32;
            let swell = 1.0 - breath * 0.5 * (1.0 - (t * std::f32::consts::TAU * 3.0).sin());
            sample / peak * 0.5 * swell * gain
        })
        .collect()
}

/// A fixed-seed linear congruential generator, as white noise in −1..1.
struct Noise(u64);

impl Noise {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 40) as f32 / 8_388_608.0) - 1.0
    }
}

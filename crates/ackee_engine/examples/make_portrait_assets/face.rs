//! `hello.facecap.ron`: the facial performance `Performance` plays.
//!
//! It is synthesised rather than recorded. The mouth is a viseme sequence — the mouth chart
//! Rhubarb Lip Sync prints, mapped onto the ARKit shapes by
//! [`ackee_anim::face::visemes_to_performance`] — for a greeting six seconds long, and the rest
//! of the face is written over it: three blinks, brows that lift on the first word and settle,
//! and a smile that arrives towards the end and stays. Nobody was filmed and no capture file
//! was downloaded, which is the point of the phase.
//!
//! **The head and the eyes stay at identity.** A performance may carry head and eye rotations,
//! and this one deliberately does not: `LookAt` owns the head and the eye chains through the
//! rig, and a performance that also turned the head would be two things fighting over one
//! joint in a sample whose whole job is to be the same twice.

use ackee_anim::face::{FACECAP_RATE, FacePerformance, MouthCue, visemes_to_performance};
use ackee_asset::face::arkit_index;

/// The file's name at the asset root.
pub const FILE: &str = "hello.facecap.ron";

/// How long the performance lasts, seconds.
pub const DURATION: f32 = 6.0;

/// The mouth, as Rhubarb's chart: "Hello. I'm Ada — come in." Closed mouths (`X`) are the
/// pauses between the phrases.
const CUES: [(f32, char); 26] = [
    (0.00, 'X'),
    (0.55, 'G'),
    (0.68, 'C'),
    (0.84, 'H'),
    (0.98, 'E'),
    (1.18, 'B'),
    (1.38, 'X'),
    (2.05, 'B'),
    (2.20, 'A'),
    (2.34, 'C'),
    (2.52, 'D'),
    (2.72, 'B'),
    (2.90, 'X'),
    (3.35, 'D'),
    (3.52, 'C'),
    (3.70, 'A'),
    (3.88, 'B'),
    (4.08, 'X'),
    (4.55, 'F'),
    (4.72, 'C'),
    (4.90, 'B'),
    (5.08, 'A'),
    (5.24, 'C'),
    (5.42, 'B'),
    (5.60, 'X'),
    (5.90, 'X'),
];

/// The three blinks: when each starts, in seconds. Each lasts [`BLINK`].
const BLINKS: [f32; 3] = [0.75, 2.95, 5.05];
/// How long a blink takes, closing and opening, seconds.
const BLINK: f32 = 0.16;

/// The performance's text.
pub fn build() -> String {
    let cues: Vec<MouthCue> = CUES
        .iter()
        .map(|&(start, shape)| MouthCue { start, shape })
        .collect();
    let mut performance = visemes_to_performance(&cues, DURATION, 0.06);
    for (index, frame) in performance.frames.iter_mut().enumerate() {
        let time = index as f32 / FACECAP_RATE;
        let blink = blink(time);
        let brow = brow(time);
        let smile = smile(time);
        let mut hold = |name: &str, weight: f32| {
            if let Some(shape) = arkit_index(name) {
                frame.weights[shape] = frame.weights[shape].max(weight).clamp(0.0, 1.0);
            }
        };
        hold("eyeBlinkLeft", blink);
        hold("eyeBlinkRight", blink);
        hold("browInnerUp", brow);
        hold("browOuterUpLeft", brow * 0.6);
        hold("browOuterUpRight", brow * 0.6);
        hold("mouthSmileLeft", smile);
        hold("mouthSmileRight", smile);
        hold("cheekSquintLeft", smile * 0.45);
        hold("cheekSquintRight", smile * 0.45);
        hold("eyeSquintLeft", smile * 0.3);
        hold("eyeSquintRight", smile * 0.3);
    }
    let performance: FacePerformance = performance;
    println!(
        "performance: {:.1} s, {} frames at {} Hz",
        performance.duration(),
        performance.frames.len(),
        performance.rate
    );
    performance.to_ron()
}

/// Smoothstep between `from` and `to`.
fn eased(value: f32, from: f32, to: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A lid closing and opening again: one triangle per blink.
fn blink(time: f32) -> f32 {
    BLINKS
        .iter()
        .map(|&start| {
            let t = (time - start) / BLINK;
            if !(0.0..=1.0).contains(&t) {
                0.0
            } else {
                1.0 - (t * 2.0 - 1.0).abs()
            }
        })
        .fold(0.0f32, f32::max)
}

/// Brows up on the first word, back down through the second phrase, never quite flat again.
fn brow(time: f32) -> f32 {
    0.12 + 0.36 * eased(time, 0.20, 0.62) * (1.0 - 0.72 * eased(time, 2.30, 3.00))
}

/// The smile arrives with the last phrase and stays for the rest of the clip.
fn smile(time: f32) -> f32 {
    0.06 + 0.52 * eased(time, 3.30, 4.60)
}

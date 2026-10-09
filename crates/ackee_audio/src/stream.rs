//! Sounds fed sample by sample from the game (Phase 61c): a player's voice, decoded as it
//! arrives.
//!
//! [`PcmStream`] is the game's end: it pushes mono samples at [`STREAM_RATE`] and sets the
//! gain and pan the voice is heard at, worked out on the game thread from where the speaker is
//! (the same [`crate::spatial::mix`] positional sounds use). The audio thread plays them in a
//! sound of ours on a bus, resampled to the device's rate. What is not played within
//! [`MAX_QUEUED`] samples is dropped from the front: a late voice is worse than a gap.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use kira::Frame;
use kira::info::Info;
use kira::sound::{Sound, SoundData};

use crate::spatial::stereo_gains;

/// Samples a second a stream is fed at.
pub const STREAM_RATE: u32 = 48_000;
/// The most a stream holds before it drops its oldest samples: a quarter of a second.
pub const MAX_QUEUED: usize = STREAM_RATE as usize / 4;

#[derive(Debug)]
struct Shared {
    samples: Mutex<VecDeque<f32>>,
    gain: AtomicU32,
    pan: AtomicU32,
    stopped: AtomicBool,
}

/// The game's end of a stream: push samples, set how it is heard, stop it.
#[derive(Debug, Clone)]
pub struct PcmStream {
    shared: Arc<Shared>,
}

impl Default for PcmStream {
    fn default() -> Self {
        Self::new()
    }
}

impl PcmStream {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                samples: Mutex::new(VecDeque::new()),
                gain: AtomicU32::new(1.0f32.to_bits()),
                pan: AtomicU32::new(0.0f32.to_bits()),
                stopped: AtomicBool::new(false),
            }),
        }
    }

    /// Queues mono samples at [`STREAM_RATE`], dropping the oldest past [`MAX_QUEUED`].
    pub fn push(&self, samples: &[f32]) {
        let mut queue = self
            .shared
            .samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.extend(samples.iter().map(|s| {
            if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        }));
        let over = queue.len().saturating_sub(MAX_QUEUED);
        queue.drain(..over);
    }

    /// Samples waiting to be played.
    pub fn queued(&self) -> usize {
        self.shared.samples.lock().map(|q| q.len()).unwrap_or(0)
    }

    /// How loud (0 to 2) and where (-1 left, 0 centre, 1 right) it is heard.
    pub fn set_mix(&self, gain: f32, pan: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let pan = if pan.is_finite() {
            pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
        self.shared.pan.store(pan.to_bits(), Ordering::Relaxed);
    }

    pub fn mix(&self) -> (f32, f32) {
        (
            f32::from_bits(self.shared.gain.load(Ordering::Relaxed)),
            f32::from_bits(self.shared.pan.load(Ordering::Relaxed)),
        )
    }

    /// Ends the stream: what is queued plays out, then the sound finishes.
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }

    pub(crate) fn data(&self) -> StreamSoundData {
        StreamSoundData {
            shared: self.shared.clone(),
        }
    }
}

/// What the audio thread plays a stream as.
pub(crate) struct StreamSoundData {
    shared: Arc<Shared>,
}

impl SoundData for StreamSoundData {
    type Error = ();
    type Handle = ();

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        Ok((
            Box::new(StreamSound {
                shared: self.shared,
                phase: 0.0,
                last: 0.0,
                next: 0.0,
            }),
            (),
        ))
    }
}

struct StreamSound {
    shared: Arc<Shared>,
    /// How far between `last` and `next` the output is, 0 to 1.
    phase: f64,
    last: f32,
    next: f32,
}

impl Sound for StreamSound {
    fn process(&mut self, out: &mut [Frame], dt: f64, _info: &Info) {
        let step = f64::from(STREAM_RATE) * dt;
        let gain = f32::from_bits(self.shared.gain.load(Ordering::Relaxed));
        let pan = f32::from_bits(self.shared.pan.load(Ordering::Relaxed));
        let [left, right] = stereo_gains(gain, pan);
        let mut queue = self
            .shared
            .samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for frame in out.iter_mut() {
            let sample = self.last + (self.next - self.last) * self.phase as f32;
            *frame = Frame {
                left: sample * left,
                right: sample * right,
            };
            self.phase += step;
            while self.phase >= 1.0 {
                self.phase -= 1.0;
                self.last = self.next;
                self.next = queue.pop_front().unwrap_or(0.0);
            }
        }
    }

    fn finished(&self) -> bool {
        self.shared.stopped.load(Ordering::Relaxed)
            && self.shared.samples.lock().map_or(true, |q| q.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_keeps_a_quarter_second_and_plays_what_it_is_given() {
        let stream = PcmStream::new();
        stream.push(&vec![0.5; MAX_QUEUED + 100]);
        assert_eq!(stream.queued(), MAX_QUEUED);
        let (mut sound, ()) = stream.data().into_sound().unwrap();
        let mut out = vec![Frame::ZERO; 480];
        sound.process(
            &mut out,
            1.0 / 48_000.0,
            &kira::info::MockInfoBuilder::new().build(),
        );
        // Centred at full gain: both ears as fed.
        assert!((out[400].left - 0.5).abs() < 1e-4, "{:?}", out[400]);
        assert_eq!(out[400].left, out[400].right);
        assert_eq!(stream.queued(), MAX_QUEUED - 480);
        stream.set_mix(0.0, 0.0);
        sound.process(
            &mut out,
            1.0 / 48_000.0,
            &kira::info::MockInfoBuilder::new().build(),
        );
        assert!(out.iter().all(|f| f.left == 0.0));
        assert!(!sound.finished());
        stream.stop();
        stream.push(&[]);
        assert!(!sound.finished(), "what is queued plays out first");
    }
}

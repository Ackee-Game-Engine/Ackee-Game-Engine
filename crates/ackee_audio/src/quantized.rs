//! Any sound started on the music's next beat or bar (Phase 83e).
//!
//! [`QuantizedSound`] wraps one of kira's sounds and holds it silent until the music's next
//! beat or bar line, then lets it play from that sample on. It reads where the music is from
//! the [`MusicClock`](crate::music::MusicClock) the music's own sound writes once a buffer,
//! works out how many samples remain to the boundary at its first buffer and counts them down,
//! so it starts inside a buffer, to the sample, rather than on a buffer's edge as kira's clock
//! timing would. With no music playing it starts at once.
//!
//! The clock is written at the end of the music's buffer. kira mixes the buses in the order
//! they were made (ambience, effects, music, then a project's), so a sound on a bus made before
//! the music's reads where the music was at the start of the buffer it is in, which is exact; a
//! sound on a bus made after it reads the buffer's end and lands a buffer late at most (ADR
//! 0108). The record writes the request with its frame, so a report compares either way.

use std::sync::Arc;

use kira::Frame;
use kira::info::Info;
use kira::sound::Sound;

use crate::music::{MusicClock, Quantize};

/// A sound held until the next beat or bar.
pub struct QuantizedSound {
    inner: Box<dyn Sound>,
    clock: Arc<MusicClock>,
    quantize: Quantize,
    /// Samples still to wait; `None` until the first buffer works it out.
    wait: Option<u64>,
}

impl std::fmt::Debug for QuantizedSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuantizedSound")
            .field("quantize", &self.quantize)
            .field("wait", &self.wait)
            .finish()
    }
}

impl QuantizedSound {
    pub fn new(inner: Box<dyn Sound>, clock: Arc<MusicClock>, quantize: Quantize) -> Self {
        Self {
            inner,
            clock,
            quantize,
            wait: None,
        }
    }
}

/// Samples from `beats` (beats since the track started) to the next `quantize` boundary at
/// `bpm` and `rate`: 0 on a boundary or for [`Quantize::Now`].
pub fn samples_to_boundary(
    beats: f64,
    bpm: f64,
    beats_per_bar: u32,
    quantize: Quantize,
    rate: f64,
) -> u64 {
    let unit = match quantize {
        Quantize::Now => return 0,
        Quantize::Beat => 1.0,
        Quantize::Bar => f64::from(beats_per_bar.max(1)),
    };
    // Within a millionth of a beat counts as on it, against rounding in the clock.
    let next = libm::ceil(beats / unit - 1.0e-6) * unit;
    let seconds = (next - beats).max(0.0) * 60.0 / bpm.max(1.0);
    libm::round(seconds * rate) as u64
}

impl Sound for QuantizedSound {
    fn process(&mut self, out: &mut [Frame], dt: f64, info: &Info) {
        let wait = *self
            .wait
            .get_or_insert_with(|| match self.clock.now_with_bar() {
                Some((bpm, beats, per_bar)) => {
                    samples_to_boundary(beats, bpm, per_bar, self.quantize, 1.0 / dt.max(1e-9))
                }
                None => 0,
            });
        let skip = (wait as usize).min(out.len());
        for frame in &mut out[..skip] {
            *frame = Frame::ZERO;
        }
        self.wait = Some(wait - skip as u64);
        if skip < out.len() {
            self.inner.process(&mut out[skip..], dt, info);
        }
    }

    fn finished(&self) -> bool {
        self.wait.is_some_and(|w| w == 0) && self.inner.finished()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_is_to_the_next_beat_or_bar() {
        // 120 bpm at 48 kHz: a beat is 24,000 samples.
        assert_eq!(
            samples_to_boundary(0.0, 120.0, 4, Quantize::Beat, 48_000.0),
            0
        );
        assert_eq!(
            samples_to_boundary(0.5, 120.0, 4, Quantize::Beat, 48_000.0),
            12_000
        );
        assert_eq!(
            samples_to_boundary(1.25, 120.0, 4, Quantize::Bar, 48_000.0),
            66_000
        );
        assert_eq!(
            samples_to_boundary(4.0, 120.0, 4, Quantize::Bar, 48_000.0),
            0
        );
        assert_eq!(
            samples_to_boundary(3.9, 120.0, 3, Quantize::Now, 48_000.0),
            0
        );
    }

    /// A sound of ones, to see where it starts.
    struct Ones(usize);

    impl Sound for Ones {
        fn process(&mut self, out: &mut [Frame], _dt: f64, _info: &Info) {
            for frame in out {
                *frame = if self.0 > 0 {
                    self.0 -= 1;
                    Frame::from_mono(1.0)
                } else {
                    Frame::ZERO
                };
            }
        }

        fn finished(&self) -> bool {
            self.0 == 0
        }
    }

    #[test]
    fn it_starts_inside_a_buffer_on_the_beat() {
        let clock: Arc<MusicClock> = Arc::default();
        // Half a beat before the next at 60 bpm and 1 kHz: 500 samples to wait.
        clock.set_for_test(60.0, 2.5, 4);
        let mut sound = QuantizedSound::new(Box::new(Ones(10)), clock, Quantize::Beat);
        let info = kira::info::MockInfoBuilder::new().build();
        let mut heard = Vec::new();
        for _ in 0..8 {
            let mut buffer = [Frame::ZERO; 64];
            sound.process(&mut buffer, 1.0 / 1_000.0, &info);
            heard.extend(buffer.iter().map(|f| f.left));
        }
        let first = heard.iter().position(|&s| s == 1.0).unwrap();
        assert_eq!(first, 500);
        assert_eq!(heard.iter().filter(|&&s| s == 1.0).count(), 10);
        assert!(sound.finished());
    }
}

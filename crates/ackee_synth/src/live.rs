//! A synth on kira's thread: the same [`Voice`] the offline render runs, fed gameplay's
//! events through a channel and drained at the start of each buffer, so they take effect at
//! the next block.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use kira::Frame;
use kira::info::Info;
use kira::sound::{Sound, SoundData};

use crate::{Event, Program, TempoSource, Voice};

/// What gameplay sends a playing synth.
pub type SynthCommand = Event;

/// What the game thread and the audio thread share of a playing synth: its gain and pan (where
/// the listener hears it from, worked out on the game thread) and whether it has finished.
#[derive(Debug)]
pub struct SynthShared {
    gain: AtomicU32,
    pan: AtomicU32,
    finished: AtomicBool,
}

/// The game thread's hold on a playing synth.
#[derive(Debug, Clone)]
pub struct SynthControl {
    sender: Arc<Mutex<mpsc::Sender<Event>>>,
    shared: Arc<SynthShared>,
}

impl SynthControl {
    /// Sends an event; it takes effect at the start of the voice's next block.
    pub fn send(&self, event: Event) {
        if let Ok(sender) = self.sender.lock() {
            let _ = sender.send(event);
        }
    }

    /// Where the listener hears it: an overall gain and a pan from -1 (left) to 1 (right).
    pub fn set_mix(&self, gain: f32, pan: f32) {
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
        self.shared.pan.store(pan.to_bits(), Ordering::Relaxed);
    }

    /// Whether it has faded out after a stop.
    pub fn finished(&self) -> bool {
        self.shared.finished.load(Ordering::Relaxed)
    }
}

/// What the audio thread plays a synth as.
pub struct SynthSoundData {
    program: Arc<Program>,
    seed: u64,
    events: mpsc::Receiver<Event>,
    shared: Arc<SynthShared>,
    tempo: Option<Arc<dyn TempoSource>>,
}

impl std::fmt::Debug for SynthSoundData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SynthSoundData")
            .field("seed", &self.seed)
            .finish_non_exhaustive()
    }
}

impl SynthSoundData {
    /// A synth of `program` with its seed and, for clocks that follow the music, where the
    /// music is; and the game thread's control of it.
    pub fn new(
        program: Arc<Program>,
        seed: u64,
        tempo: Option<Arc<dyn TempoSource>>,
    ) -> (SynthControl, Self) {
        let (sender, events) = mpsc::channel();
        let shared = Arc::new(SynthShared {
            gain: AtomicU32::new(1.0f32.to_bits()),
            pan: AtomicU32::new(0.0f32.to_bits()),
            finished: AtomicBool::new(false),
        });
        (
            SynthControl {
                sender: Arc::new(Mutex::new(sender)),
                shared: shared.clone(),
            },
            Self {
                program,
                seed,
                events,
                shared,
                tempo,
            },
        )
    }
}

impl SynthSoundData {
    /// The synth as kira's sound, for [`ackee_audio::Audio::play_custom`].
    pub fn into_boxed(self) -> Box<dyn Sound> {
        Box::new(SynthSound {
            data: Some(self),
            voice: None,
            scratch: Vec::new(),
            shared: None,
        })
    }
}

impl SoundData for SynthSoundData {
    type Error = ();
    type Handle = ();

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        Ok((self.into_boxed(), ()))
    }
}

struct SynthSound {
    /// Until the first buffer says the device's rate.
    data: Option<SynthSoundData>,
    voice: Option<(Voice, mpsc::Receiver<Event>)>,
    scratch: Vec<[f32; 2]>,
    shared: Option<Arc<SynthShared>>,
}

impl Sound for SynthSound {
    fn process(&mut self, out: &mut [Frame], dt: f64, _info: &Info) {
        if let Some(data) = self.data.take() {
            let rate = (1.0 / dt.max(1e-9)).round() as u32;
            let mut voice = Voice::new(data.program, rate, data.seed);
            voice.set_tempo_source(data.tempo);
            self.voice = Some((voice, data.events));
            self.shared = Some(data.shared);
        }
        let (Some((voice, events)), Some(shared)) = (self.voice.as_mut(), self.shared.as_ref())
        else {
            out.fill(Frame::ZERO);
            return;
        };
        while let Ok(event) = events.try_recv() {
            voice.apply(event);
        }
        self.scratch.resize(out.len(), [0.0; 2]);
        voice.render(&mut self.scratch);
        let gain = f32::from_bits(shared.gain.load(Ordering::Relaxed));
        let pan = f32::from_bits(shared.pan.load(Ordering::Relaxed));
        let [left, right] = ackee_audio::spatial::stereo_gains(gain, pan);
        for (frame, [l, r]) in out.iter_mut().zip(&self.scratch) {
            *frame = Frame {
                left: l * left,
                right: r * right,
            };
        }
        if voice.finished() {
            shared.finished.store(true, Ordering::Relaxed);
        }
    }

    fn finished(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|s| s.finished.load(Ordering::Relaxed))
    }
}

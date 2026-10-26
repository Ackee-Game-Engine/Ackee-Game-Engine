//! The audio debugger in the editor (Phase 83a): what the editor's Audio panel and the MCP
//! tools read from the world being played, through [`ackee_engine::mix_desk`].
//!
//! While the panel is open the world's [`ackee_engine::mix_desk::AudioDebugger`] records a
//! picture of the mix every frame, so the panel's scrubber can go back over the run (a replay
//! included); live, it shows the frame being played.

use ackee_engine::audio::{AudioDebugView, Diagnosis};

use crate::Editor;

/// Where the panel is looking: the frame being played, or a frame the timeline holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioScrub {
    #[default]
    Live,
    Frame(u64),
}

impl Editor {
    /// Starts or stops recording the audio debugger's timeline in the world being played.
    pub fn set_audio_recording(&mut self, on: bool) {
        ackee_engine::mix_desk::set_recording(self.world_mut(), on);
    }

    /// Whether the timeline is recording.
    pub fn audio_recording(&self) -> bool {
        self.world()
            .resource::<ackee_engine::mix_desk::AudioDebugger>()
            .is_some_and(|debugger| debugger.recording)
    }

    /// The first and last frames the timeline holds.
    pub fn audio_timeline_range(&self) -> Option<(u64, u64)> {
        self.world()
            .resource::<ackee_engine::mix_desk::AudioDebugger>()
            .and_then(|debugger| debugger.timeline.range())
    }

    /// The mix live, or at a frame the timeline holds.
    pub fn audio_view(&mut self, scrub: AudioScrub) -> Option<AudioDebugView> {
        let frame = match scrub {
            AudioScrub::Live => None,
            AudioScrub::Frame(frame) => Some(frame),
        };
        ackee_engine::mix_desk::debug_view(self.world_mut(), frame)
    }

    /// Why a sound is not heard, live or at a frame the timeline holds.
    pub fn audio_why_silent(&mut self, sound: &str, scrub: AudioScrub) -> Option<Diagnosis> {
        self.audio_view(scrub)
            .map(|view| ackee_engine::audio::why_silent(&view, sound))
    }
}

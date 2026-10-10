//! Synths (ABI 1.45, Phase 64).
//!
//! A synth is a `*.synth.ron` graph of signal nodes (oscillators, noise, samples, envelopes,
//! filters and effects, sequencers) the engine plays on the audio thread. Start one by path,
//! then set its parameters and fire its triggers by the names its graph gives them; each
//! change reaches it at the start of its next block. What gameplay does to a synth is in the
//! run's report, rendered to the bit.
//!
//! On an engine older than 1.45 nothing plays.

use ackee_script_api::*;

use crate::{Context, Vec3};

/// A playing synth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SynthHandle(pub u32);

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl Context<'_> {
    /// Whether the engine has synths (ABI 1.45).
    pub fn has_synths(&self) -> bool {
        self.api().abi_minor >= ACKEE_SYNTH_MINOR
    }

    /// Starts a synth heard everywhere at once.
    pub fn play_synth(&mut self, path: &str, volume: f32) -> Option<SynthHandle> {
        if !self.has_synths() {
            return None;
        }
        // SAFETY: `path` is valid for its length.
        let synth = unsafe {
            (self.api().synth_play)(self.raw.host, path.as_ptr().cast(), path.len(), volume)
        };
        (synth != 0).then_some(SynthHandle(synth))
    }

    /// Starts a synth heard from a point in the world.
    pub fn play_synth_at(
        &mut self,
        path: &str,
        position: Vec3,
        volume: f32,
    ) -> Option<SynthHandle> {
        if !self.has_synths() {
            return None;
        }
        let at = raw(position);
        // SAFETY: `path` is valid for its length and `at` readable.
        let synth = unsafe {
            (self.api().synth_play_at)(self.raw.host, path.as_ptr().cast(), path.len(), &at, volume)
        };
        (synth != 0).then_some(SynthHandle(synth))
    }

    /// Sets a parameter by name.
    pub fn set_synth_parameter(&mut self, synth: SynthHandle, parameter: &str, value: f32) -> bool {
        // SAFETY: `parameter` is valid for its length.
        self.has_synths()
            && unsafe {
                (self.api().synth_set)(
                    self.raw.host,
                    synth.0,
                    parameter.as_ptr().cast(),
                    parameter.len(),
                    value,
                )
            }
    }

    /// A parameter as gameplay last set it (its default before that).
    pub fn synth_parameter(&self, synth: SynthHandle, parameter: &str) -> Option<f32> {
        if !self.has_synths() {
            return None;
        }
        let mut value = 0.0f32;
        // SAFETY: `parameter` is valid and `value` writable.
        let found = unsafe {
            (self.api().synth_get)(
                self.raw.host,
                synth.0,
                parameter.as_ptr().cast(),
                parameter.len(),
                &mut value,
            )
        };
        found.then_some(value)
    }

    /// Fires a trigger by name.
    pub fn fire_synth_trigger(&mut self, synth: SynthHandle, trigger: &str) -> bool {
        // SAFETY: `trigger` is valid for its length.
        self.has_synths()
            && unsafe {
                (self.api().synth_trigger)(
                    self.raw.host,
                    synth.0,
                    trigger.as_ptr().cast(),
                    trigger.len(),
                )
            }
    }

    /// Moves where a synth is heard from.
    pub fn set_synth_position(&mut self, synth: SynthHandle, position: Vec3) -> bool {
        let at = raw(position);
        // SAFETY: `at` is readable.
        self.has_synths() && unsafe { (self.api().synth_set_position)(self.raw.host, synth.0, &at) }
    }

    /// Fades a synth out over `seconds` and ends it.
    pub fn stop_synth(&mut self, synth: SynthHandle, seconds: f32) -> bool {
        // SAFETY: plain values.
        self.has_synths() && unsafe { (self.api().synth_stop)(self.raw.host, synth.0, seconds) }
    }

    /// Whether a synth is playing: started and not stopped.
    pub fn synth_playing(&self, synth: SynthHandle) -> bool {
        // SAFETY: plain values.
        self.has_synths() && unsafe { (self.api().synth_playing)(self.raw.host, synth.0) }
    }
}

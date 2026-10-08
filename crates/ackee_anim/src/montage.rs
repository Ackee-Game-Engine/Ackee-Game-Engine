//! Montages (Phase 42d): one-shots -- an attack, a reload, a wave -- played into a named slot
//! of an animation graph over whatever the graph is doing there, without owning its state
//! machine.
//!
//! A graph says where one may go with a slot node (`anim.slot`): a pose passed through, a name,
//! and the joint the slot reaches down from (the spine for an upper body). Gameplay plays a
//! [`Montage`] into it by name ([`crate::GraphState::play_montage`]); while it plays, its clip is
//! layered over the slot's pose under that mask, eased in and out, and the graph under it --
//! the legs' state machine -- runs exactly as it would have. A montage has named sections to
//! start at or jump to. Each one ends with a [`MontageResult`]: it ran to its end, a second
//! montage played into its slot interrupted it, or it was stopped.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// What a montage file is called: `<name>.montage.ron`.
pub const MONTAGE_SUFFIX: &str = ".montage.ron";

/// A one-shot to play into a slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Montage {
    /// The clip, by name in the character's clip set.
    pub clip: String,
    /// Named times in the clip to start at or jump to, in any order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<MontageSection>,
    /// Seconds it eases in over, from the slot's own pose.
    pub blend_in: f32,
    /// Seconds before its end it eases back out over.
    pub blend_out: f32,
    pub speed: f32,
}

impl Default for Montage {
    fn default() -> Self {
        Self {
            clip: String::new(),
            sections: Vec::new(),
            blend_in: 0.15,
            blend_out: 0.2,
            speed: 1.0,
        }
    }
}

impl Montage {
    /// A montage of a clip with the default blends and no sections.
    pub fn of(clip: &str) -> Self {
        Self {
            clip: clip.to_owned(),
            ..Default::default()
        }
    }

    /// Where a section starts, in seconds.
    pub fn section(&self, name: &str) -> Option<f32> {
        self.sections
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.time)
    }

    /// Parses a montage file's text; `path` is for the message.
    pub fn parse(text: &str, path: &std::path::Path) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))
    }
}

/// A named time in a montage's clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MontageSection {
    pub name: String,
    pub time: f32,
}

/// How a montage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MontageResult {
    /// It played to the end of its clip.
    Completed,
    /// Another montage was played into its slot.
    Interrupted,
    /// Gameplay stopped it.
    Stopped,
}

/// A montage that ended, by the id [`crate::GraphState::play_montage`] gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct MontageEnd {
    pub id: u32,
    pub slot: Arc<str>,
    pub result: MontageResult,
}

/// A montage playing in a slot.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MontagePlay {
    pub(crate) id: u32,
    pub(crate) montage: Montage,
    /// Seconds into the clip.
    pub(crate) time: f32,
    /// Seconds since it started, for the blend in.
    pub(crate) elapsed: f32,
    /// A stop under way: when it began (in `elapsed`), over how long, from what weight.
    pub(crate) stopping: Option<(f32, f32, f32)>,
    /// The weight it was drawn at last.
    pub(crate) weight: f32,
}

impl MontagePlay {
    /// How much of the montage is drawn with its clip at `time`, `elapsed` seconds in.
    pub(crate) fn weight_at(&self, duration: f32) -> f32 {
        let m = &self.montage;
        let blend_in = match m.blend_in > 0.0 {
            true => (self.elapsed / m.blend_in).min(1.0),
            false => 1.0,
        };
        let blend_out = match m.blend_out > 0.0 {
            true => ((duration - self.time) / m.blend_out).clamp(0.0, 1.0),
            false => 1.0,
        };
        let stop = match self.stopping {
            Some((start, seconds, from)) if seconds > 0.0 => {
                from * (1.0 - (self.elapsed - start) / seconds).clamp(0.0, 1.0)
            }
            Some(_) => 0.0,
            None => 1.0,
        };
        blend_in.min(blend_out).min(stop)
    }
}

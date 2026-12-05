//! Pipelines warmed before play (Phase 100A13).
//!
//! Most of the renderer's pipelines are built when it starts. The rest are built the first
//! frame that needs one -- today the vertex-shader morph pipelines of the Downlevel tier,
//! which is the mobile tier -- and on a phone a pipeline compiled mid-frame is a visible
//! hitch: the first time a face talks, the first time a character casts a shadow.
//!
//! A test run of a level records what it had to build ([`crate::Renderer::pipeline_warm_list`])
//! into `<scene>.pipelines.ron` beside the scene; a run that loads the level builds the list
//! first ([`crate::Renderer::warm_pipelines`]), through the pipeline cache where the backend
//! has one, and [`crate::Renderer::pipelines_built_since_load`] stays at zero. Shaders are
//! already compiled ahead of time by the cook (Phase 92); this is the other half.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::MaterialTemplate;

/// A morphing forward pipeline: its material template and how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WarmForward {
    pub template: MaterialTemplate,
    pub skinned: bool,
    pub double_sided: bool,
    pub mirrored: bool,
}

/// What a level builds on demand, to build at load instead.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineWarmList {
    pub forward: Vec<WarmForward>,
    /// The overdraw view's morphing pipelines, by whether they are skinned.
    pub overdraw: Vec<bool>,
    /// The morphing shadow pipelines: `(shadow mode, skinned)`.
    pub shadows: Vec<(u8, bool)>,
}

impl PipelineWarmList {
    pub fn is_empty(&self) -> bool {
        self.forward.is_empty() && self.overdraw.is_empty() && self.shadows.is_empty()
    }

    /// Puts every list in order, without repeats, so the same level records the same file.
    pub fn sort(&mut self) {
        self.forward
            .sort_by_key(|w| (w.template as u8, w.skinned, w.double_sided, w.mirrored));
        self.forward.dedup();
        self.overdraw.sort();
        self.overdraw.dedup();
        self.shadows.sort();
        self.shadows.dedup();
    }

    /// Adds another run's list: what any of them built.
    pub fn merge(&mut self, other: &Self) {
        self.forward.extend_from_slice(&other.forward);
        self.overdraw.extend_from_slice(&other.overdraw);
        self.shadows.extend_from_slice(&other.shadows);
        self.sort();
    }

    /// The file a scene's list is kept in: `<scene>.pipelines.ron` beside it.
    pub fn path_for_scene(scene: &Path) -> PathBuf {
        let mut name = scene.file_stem().unwrap_or_default().to_owned();
        name.push(".pipelines.ron");
        scene.with_file_name(name)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("invalid pipeline list `{}`: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::new())
            .map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_merge_sorted_and_round_trip() {
        let mut a = PipelineWarmList {
            forward: vec![WarmForward {
                template: MaterialTemplate::Unlit,
                skinned: false,
                double_sided: false,
                mirrored: false,
            }],
            overdraw: vec![false],
            shadows: vec![(1, true)],
        };
        let b = PipelineWarmList {
            overdraw: vec![true, false],
            shadows: vec![(0, false), (1, true)],
            ..Default::default()
        };
        a.merge(&b);
        assert_eq!(a.overdraw, [false, true]);
        assert_eq!(a.shadows, [(0, false), (1, true)]);
        let text = ron::to_string(&a).unwrap();
        assert_eq!(ron::from_str::<PipelineWarmList>(&text).unwrap(), a);
        assert_eq!(
            PipelineWarmList::path_for_scene(Path::new("levels/villa.scene.ron")),
            Path::new("levels/villa.scene.pipelines.ron")
        );
    }
}

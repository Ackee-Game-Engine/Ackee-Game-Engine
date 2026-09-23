//! Autosaving: a copy of the open scene with its unsaved edits, written every few minutes to
//! `.ackee/autosave/` in the project, and recovered as the unsaved state of the scene it came
//! from (so its asset paths, which are relative to the scene's folder, still resolve).

use std::path::{Path, PathBuf};

use ackee_engine::scene::format::SceneFile;

use crate::editor::Editor;

impl Editor {
    /// Where autosaves go: `.ackee/autosave` in the project, or beside the asset directory
    /// without one.
    pub fn autosave_dir(&self) -> PathBuf {
        match self.project() {
            Some(project) => project.dir.join(".ackee").join("autosave"),
            None => self.asset_root().join(".ackee").join("autosave"),
        }
    }

    /// The open scene's autosave file (whether or not one has been written).
    pub fn autosave_path(&self) -> PathBuf {
        let name = self
            .scene_path()
            .and_then(Path::file_stem)
            .map_or_else(|| "untitled".into(), |s| s.to_string_lossy().into_owned());
        self.autosave_dir().join(format!("{name}.autosave.ron"))
    }

    /// Writes the open scene, unsaved edits and all, to its autosave file, leaving the scene
    /// and its saved state alone. Does nothing while playing or with nothing unsaved.
    pub fn write_autosave(&self) -> Result<Option<PathBuf>, String> {
        if !self.is_editing() || !self.is_dirty() {
            return Ok(None);
        }
        let path = self.autosave_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        self.document().save(&path).map_err(|e| e.to_string())?;
        Ok(Some(path))
    }

    /// The open scene's autosave, if there is one newer than the scene's file: edits that
    /// were never saved.
    pub fn newer_autosave(&self) -> Option<PathBuf> {
        let autosave = self.autosave_path();
        let written = std::fs::metadata(&autosave).ok()?.modified().ok()?;
        let saved = self
            .scene_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        saved
            .is_none_or(|saved| written > saved)
            .then_some(autosave)
    }

    /// Replaces the open scene's contents with an autosave of it, as unsaved changes: the
    /// scene keeps its file (saving writes there) and the undo history starts again.
    pub fn recover_autosave(&mut self, autosave: &Path) -> Result<(), String> {
        self.require_editing()?;
        let scene = SceneFile::load(autosave).map_err(|e| e.to_string())?;
        self.replace_document_unsaved(scene);
        Ok(())
    }
}

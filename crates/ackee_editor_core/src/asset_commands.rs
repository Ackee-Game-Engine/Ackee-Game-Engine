//! Asset edits with no form of their own yet: a texture's settings side-car written as an undo
//! step, and every changed source reimported as one.
//!
//! The MCP server's `assets.settings_set` and `assets.reimport` are built on these, so an
//! assistant's change lands in the same history as a person's and Ctrl+Z takes it back.

use std::path::{Path, PathBuf};

use ackee_engine::scene::texture_settings::TextureSettings;

use crate::editor::Editor;
use crate::history::Edit;
use crate::import::ImportedFile;

impl Editor {
    /// Writes a texture's `<texture>.texture.ron` as an undo step.
    ///
    /// Settings that say nothing remove the file rather than write an empty one: a texture
    /// without a side-car cooks exactly as the defaults say, and a folder of maps stays free
    /// of files that carry no information.
    pub fn set_texture_settings(
        &mut self,
        texture: &Path,
        settings: &TextureSettings,
    ) -> Result<(), String> {
        settings.validate()?;
        let path = TextureSettings::path_for(texture);
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the texture is outside the asset directory".to_owned())?
            .to_path_buf();
        let after = (!settings.is_default()).then(|| settings.to_ron());
        let before = std::fs::read_to_string(&path).ok();
        let name = texture
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after,
            },
            &format!("Texture Settings of {name}"),
            None,
        )?;
        self.history.seal();
        Ok(())
    }

    /// Reimports every model whose source changed since it was imported, as one undo step.
    ///
    /// The sources are looked at now rather than on the next poll, so a call made straight
    /// after an export sees it. A model that fails to reimport is reported with why, and the
    /// rest go on.
    pub fn reimport_changed(&mut self) -> Vec<(PathBuf, Result<ImportedFile, String>)> {
        self.check_source_changes();
        let first = self.history.next_id();
        let results: Vec<(PathBuf, Result<ImportedFile, String>)> = self
            .pending_source_changes()
            .into_iter()
            .map(|change| {
                let result = self.reimport_model(&change.model);
                (change.model, result)
            })
            .collect();
        let steps = (self.history.next_id() - first) as usize;
        let done = results.iter().filter(|(_, result)| result.is_ok()).count();
        self.history
            .combine_last(steps, format!("Reimport {done} Models"));
        self.history.seal();
        results
    }
}

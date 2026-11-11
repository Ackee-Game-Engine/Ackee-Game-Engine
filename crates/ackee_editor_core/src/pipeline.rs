//! Pipeline actions (Phase 84, ADR 0113): undo groups for scripts, and batch actions across
//! many assets.
//!
//! - **Undo groups** (84a): a script driving the editor through MCP makes many calls, and a
//!   person expects to take the whole script back with one Ctrl+Z. [`Editor::begin_undo_group`]
//!   marks where the script started; [`Editor::end_undo_group`] joins every undo step since
//!   into one.
//! - **Batch actions** (84c): rename by rule ([`RenameRule`]), resize textures
//!   ([`ResizeRule`]) and reimport models, each across a [`Selection`] (named assets or a
//!   search of the asset registry), each one undo step, each able to say what it would do
//!   without doing it. The MCP server's `batch.*` tools, the Python package and the editor's
//!   Pipeline panel are all built on these.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_engine::assetdb::Query;
use ackee_engine::scene::texture_settings::TextureSettings;
use serde::Serialize;

use crate::assets::{AssetKind, classify};
use crate::editor::Editor;
use crate::history::Edit;

/// Which assets a batch action works on: assets named by path, and the results of a search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    /// Assets by name (relative to the asset root, forward slashes).
    pub paths: Vec<String>,
    /// A search of the asset registry (73c's words, types, tags, licences and folder).
    pub query: Option<Query>,
}

impl Selection {
    pub fn paths(paths: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            paths: paths.into_iter().map(Into::into).collect(),
            query: None,
        }
    }

    pub fn query(query: Query) -> Self {
        Self {
            paths: Vec::new(),
            query: Some(query),
        }
    }
}

/// How a name changes case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Lower,
    Upper,
    /// `Rock Wall-Big` → `rock_wall_big`.
    Snake,
}

impl Case {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "lower" => Some(Case::Lower),
            "upper" => Some(Case::Upper),
            "snake" => Some(Case::Snake),
            _ => None,
        }
    }
}

/// Numbers the renamed assets in path order: `start`, padded to `digits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbering {
    pub start: u32,
    pub digits: u32,
    /// Between the name and its number.
    pub separator: String,
}

/// How a batch rename makes each new name from the old one. Only the name changes: the
/// folder stays, and so does everything from the first `.` on (`gold.material.ron` keeps
/// `.material.ron`). The steps run in this order: find and replace, case, prefix and suffix,
/// number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameRule {
    /// Text to find in the name; every occurrence is replaced. Empty finds nothing.
    pub find: String,
    pub replace: String,
    pub case: Option<Case>,
    pub prefix: String,
    pub suffix: String,
    pub number: Option<Numbering>,
}

/// The characters a name cannot have on some system the project may be opened on.
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Splits `gold.material.ron` into `gold` and `.material.ron`.
pub fn split_name(file_name: &str) -> (&str, &str) {
    match file_name.find('.') {
        Some(0) | None => (file_name, ""),
        Some(dot) => file_name.split_at(dot),
    }
}

fn snake(text: &str) -> String {
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for c in text.chars() {
        if c.is_alphanumeric() {
            let boundary = c.is_uppercase() && previous.is_some_and(char::is_lowercase);
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        previous = Some(c);
    }
    out.trim_end_matches('_').to_owned()
}

impl RenameRule {
    /// The new name of the `index`th asset (in path order) called `stem`.
    pub fn apply(&self, stem: &str, index: usize) -> String {
        let mut name = if self.find.is_empty() {
            stem.to_owned()
        } else {
            stem.replace(&self.find, &self.replace)
        };
        name = match self.case {
            Some(Case::Lower) => name.to_lowercase(),
            Some(Case::Upper) => name.to_uppercase(),
            Some(Case::Snake) => snake(&name),
            None => name,
        };
        name = format!("{}{name}{}", self.prefix, self.suffix);
        if let Some(number) = &self.number {
            let value = u64::from(number.start) + index as u64;
            name = format!(
                "{name}{}{value:0width$}",
                number.separator,
                width = number.digits as usize
            );
        }
        name
    }

    /// Whether the rule changes anything at all.
    pub fn is_empty(&self) -> bool {
        self.find.is_empty()
            && self.case.is_none()
            && self.prefix.is_empty()
            && self.suffix.is_empty()
            && self.number.is_none()
    }
}

/// How a batch resize sets each texture's largest cooked size (its side-car's `max_size`).
/// The source image is never touched: the cooker makes the smaller texture, and taking the
/// setting away gives the full size back.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ResizeRule {
    /// The largest side in pixels, for the full tier.
    pub max_size: Option<u32>,
    /// Or a fraction of the source's largest side, rounded down to a power of two.
    pub scale: Option<f32>,
    /// The largest side on Downlevel cards, when given.
    pub downlevel: Option<u32>,
}

/// One asset a batch action changed or would change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: String,
    /// What it becomes: a new path, a size, or what was reimported.
    pub to: String,
}

/// What a batch action did, or would do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BatchOutcome {
    pub changes: Vec<Change>,
    /// Assets that could not be changed, with why. The others still were.
    pub failed: Vec<Change>,
    /// Assets the selection named that the action does not apply to (not a texture, not an
    /// imported model, already so named).
    pub skipped: Vec<String>,
    /// The undo step it made; `None` for a dry run or when nothing changed.
    pub undo: Option<String>,
}

fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

/// The largest power of two that is at most `value` (at least 1).
fn power_of_two_below(value: f32) -> u32 {
    let value = value.max(1.0).min(u32::MAX as f32) as u32;
    1 << (31 - value.leading_zeros())
}

impl Editor {
    /// Starts an undo group: what is returned goes to [`Self::end_undo_group`]. The step
    /// before it is sealed, so a script's first edit never merges into a person's.
    pub fn begin_undo_group(&mut self) -> u64 {
        self.history.seal();
        self.history.next_id()
    }

    /// Joins every undo step made since `first` (from [`Self::begin_undo_group`]) into one
    /// called `label`. Returns how many steps it joined; one step is only renamed.
    pub fn end_undo_group(&mut self, first: u64, label: &str) -> usize {
        self.history.seal();
        let steps = self
            .history
            .undo_steps()
            .rev()
            .take_while(|(id, _)| *id >= first)
            .count();
        match steps {
            0 => {}
            1 => self.history.relabel_last(label),
            _ => self.history.combine_last(steps, label),
        }
        self.history.seal();
        steps
    }

    /// An asset name, from a path relative to the asset root or absolute inside it.
    fn batch_name(&self, path: &str) -> Result<String, String> {
        let given = Path::new(path);
        let full = if given.is_absolute() {
            given.to_path_buf()
        } else {
            self.asset_root().join(given)
        };
        let relative = full
            .strip_prefix(self.asset_root())
            .map_err(|_| format!("`{path}` is not in the asset directory"))?;
        let name = relative.to_string_lossy().replace('\\', "/");
        if name.split('/').any(|part| part == "..") {
            return Err(format!("`{path}` leaves the asset directory"));
        }
        if !full.exists() {
            return Err(format!("there is no asset `{name}`"));
        }
        Ok(name)
    }

    /// The assets a selection names, sorted and without repeats.
    pub fn resolve_selection(&mut self, selection: &Selection) -> Result<Vec<String>, String> {
        let mut names = BTreeSet::new();
        for path in &selection.paths {
            names.insert(self.batch_name(path)?);
        }
        if let Some(query) = &selection.query {
            for record in self.find_assets(query)? {
                names.insert(record.path);
            }
        }
        Ok(names.into_iter().collect())
    }

    /// The renames a rule makes over a selection, checked: no empty or unusable name, no two
    /// assets given one name, no name that another file already has. Assets whose name does
    /// not change are skipped.
    pub fn plan_rename(
        &mut self,
        selection: &Selection,
        rule: &RenameRule,
    ) -> Result<BatchOutcome, String> {
        if rule.is_empty() {
            return Err(
                "the rule changes nothing: give find, case, prefix, suffix or number".into(),
            );
        }
        let names = self.resolve_selection(selection)?;
        let mut outcome = BatchOutcome::default();
        let mut taken = BTreeSet::new();
        for (index, name) in names.iter().enumerate() {
            let (folder, file) = match name.rsplit_once('/') {
                Some((folder, file)) => (Some(folder), file),
                None => (None, name.as_str()),
            };
            let (stem, extension) = split_name(file);
            let new_stem = rule.apply(stem, index);
            if new_stem.trim().is_empty() || new_stem.contains(FORBIDDEN) || new_stem.contains('.')
            {
                return Err(format!(
                    "the rule turns `{name}` into `{new_stem}`, which cannot be a name"
                ));
            }
            if new_stem == stem {
                outcome.skipped.push(name.clone());
                continue;
            }
            let new_name = match folder {
                Some(folder) => format!("{folder}/{new_stem}{extension}"),
                None => format!("{new_stem}{extension}"),
            };
            // A change of case alone is the same file on Windows and macOS.
            let same_file = new_name.to_lowercase() == name.to_lowercase();
            if self.asset_root().join(&new_name).exists() && !same_file {
                return Err(format!(
                    "the rule turns `{name}` into `{new_name}`, which is already there"
                ));
            }
            if !taken.insert(new_name.to_lowercase()) {
                return Err(format!(
                    "the rule gives two assets the name `{new_name}`; add a number"
                ));
            }
            outcome.changes.push(Change {
                path: name.clone(),
                to: new_name,
            });
        }
        Ok(outcome)
    }

    /// Renames every asset of a selection by a rule, as **one undo step**: each moves as
    /// [`Self::move_asset`] moves it (references rewritten, a redirect left), and the moves
    /// are joined. With `dry_run` nothing changes and the plan comes back.
    pub fn rename_by_rule(
        &mut self,
        selection: &Selection,
        rule: &RenameRule,
        dry_run: bool,
    ) -> Result<BatchOutcome, String> {
        self.require_editing()?;
        let mut plan = self.plan_rename(selection, rule)?;
        if dry_run || plan.changes.is_empty() {
            return Ok(plan);
        }
        let first = self.begin_undo_group();
        let mut done = Vec::new();
        for change in std::mem::take(&mut plan.changes) {
            let from = self.asset_root().join(&change.path);
            let to = self.asset_root().join(&change.to);
            match self.move_asset(&from, &to) {
                Ok(_) => done.push(change),
                Err(error) => plan.failed.push(Change {
                    path: change.path,
                    to: error,
                }),
            }
        }
        plan.changes = done;
        if !plan.changes.is_empty() {
            let label = format!("Rename {} by Rule", plural(plan.changes.len(), "Asset"));
            self.end_undo_group(first, &label);
            plan.undo = Some(label);
        }
        Ok(plan)
    }

    /// Sets the largest cooked size of every texture in a selection, as **one undo step**:
    /// each texture's `<texture>.texture.ron` gets the new `max_size` (written, or removed
    /// when it would say nothing). Assets that are not textures are skipped. With `dry_run`
    /// nothing changes and the sizes come back.
    pub fn resize_textures(
        &mut self,
        selection: &Selection,
        rule: &ResizeRule,
        dry_run: bool,
    ) -> Result<BatchOutcome, String> {
        self.require_editing()?;
        if rule.max_size.is_none() && rule.scale.is_none() && rule.downlevel.is_none() {
            return Err("give `max_size`, `scale` or `downlevel`".into());
        }
        if let Some(scale) = rule.scale
            && !(scale > 0.0 && scale <= 1.0)
        {
            return Err("`scale` is a fraction of the source's size, above 0 and at most 1".into());
        }
        let names = self.resolve_selection(selection)?;
        let mut outcome = BatchOutcome::default();
        let mut edits = Vec::new();
        for name in names {
            let texture = self.asset_root().join(&name);
            if classify(&texture) != AssetKind::Texture {
                outcome.skipped.push(name);
                continue;
            }
            let full = match (rule.max_size, rule.scale) {
                (Some(size), _) => Some(size),
                (None, Some(scale)) => match image::image_dimensions(&texture) {
                    Ok((width, height)) => {
                        Some(power_of_two_below(width.max(height) as f32 * scale))
                    }
                    Err(error) => {
                        outcome.failed.push(Change {
                            path: name,
                            to: format!("cannot read its size: {error}"),
                        });
                        continue;
                    }
                },
                (None, None) => None,
            };
            let mut settings = match TextureSettings::load_for(&texture) {
                Ok(settings) => settings,
                Err(error) => {
                    outcome.failed.push(Change {
                        path: name,
                        to: error.to_string(),
                    });
                    continue;
                }
            };
            if let Some(full) = full {
                settings.max_size.full = Some(full);
            }
            if let Some(downlevel) = rule.downlevel {
                settings.max_size.downlevel = Some(downlevel);
            }
            if let Err(error) = settings.validate() {
                outcome.failed.push(Change {
                    path: name,
                    to: error,
                });
                continue;
            }
            let file = TextureSettings::path_for(&texture);
            let before = std::fs::read_to_string(&file).ok();
            let after = (!settings.is_default()).then(|| settings.to_ron());
            let size = |size: Option<u32>| size.map_or("source".to_owned(), |s| s.to_string());
            let to = format!(
                "{} (downlevel {})",
                size(settings.max_size.full),
                size(settings.max_size.downlevel)
            );
            if before == after {
                outcome.skipped.push(name);
                continue;
            }
            let relative = file
                .strip_prefix(self.asset_root())
                .map_err(|_| format!("`{}` is outside the asset directory", file.display()))?
                .to_path_buf();
            edits.push(Edit::File {
                path: relative,
                before,
                after,
            });
            outcome.changes.push(Change { path: name, to });
        }
        if dry_run || edits.is_empty() {
            return Ok(outcome);
        }
        let label = format!("Resize {}", plural(outcome.changes.len(), "Texture"));
        self.perform_batch(edits, &label, None)?;
        self.history.seal();
        outcome.undo = Some(label);
        Ok(outcome)
    }

    /// Imports every model of a selection again from its recorded source, as **one undo
    /// step**. Assets that are not imported models are skipped; a model that fails is
    /// reported with why and the rest go on. With `dry_run` the models come back unchanged.
    pub fn reimport_selection(
        &mut self,
        selection: &Selection,
        dry_run: bool,
    ) -> Result<BatchOutcome, String> {
        self.require_editing()?;
        let names = self.resolve_selection(selection)?;
        let mut outcome = BatchOutcome::default();
        let mut models: Vec<(String, PathBuf, String)> = Vec::new();
        for name in names {
            let model = self.asset_root().join(&name);
            let imported = matches!(classify(&model), AssetKind::Model | AssetKind::VirtualMesh);
            match imported
                .then(|| ackee_import::recorded_source(&model))
                .transpose()
            {
                Ok(Some((_, source))) => {
                    models.push((name, model, source.display().to_string()));
                }
                _ => outcome.skipped.push(name),
            }
        }
        if dry_run {
            outcome.changes = models
                .into_iter()
                .map(|(path, _, source)| Change { path, to: source })
                .collect();
            return Ok(outcome);
        }
        let first = self.begin_undo_group();
        for (name, model, source) in models {
            match self.reimport_model(&model) {
                Ok(_) => outcome.changes.push(Change {
                    path: name,
                    to: source,
                }),
                Err(error) => outcome.failed.push(Change {
                    path: name,
                    to: error,
                }),
            }
        }
        if !outcome.changes.is_empty() {
            let label = format!("Reimport {}", plural(outcome.changes.len(), "Model"));
            self.end_undo_group(first, &label);
            outcome.undo = Some(label);
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_finds_replaces_cases_affixes_and_numbers_in_that_order() {
        let rule = RenameRule {
            find: "Rock".into(),
            replace: "Stone".into(),
            case: Some(Case::Snake),
            prefix: "T_".into(),
            suffix: "_D".into(),
            number: Some(Numbering {
                start: 1,
                digits: 2,
                separator: "_".into(),
            }),
        };
        assert_eq!(rule.apply("RockWall Big", 0), "T_stone_wall_big_D_01");
        assert_eq!(rule.apply("RockWall Big", 9), "T_stone_wall_big_D_10");
        assert_eq!(snake("albedoMap-2K"), "albedo_map_2k");
        assert_eq!(split_name("gold.material.ron"), ("gold", ".material.ron"));
        assert_eq!(split_name(".hidden"), (".hidden", ""));
        assert!(RenameRule::default().is_empty());
    }

    #[test]
    fn powers_of_two_round_down() {
        assert_eq!(power_of_two_below(1000.0), 512);
        assert_eq!(power_of_two_below(1024.0), 1024);
        assert_eq!(power_of_two_below(0.3), 1);
    }
}

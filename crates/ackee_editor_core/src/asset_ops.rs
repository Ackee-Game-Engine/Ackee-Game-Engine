//! What the content browser does to files: search the asset directory, find what refers to
//! an asset, rename (updating those references), duplicate, delete into a trash folder the
//! user can recover from, and make folders.
//!
//! Assets refer to each other by their path in the asset directory, written as a quoted
//! string with forward slashes (`"models/robot.gltf"`) in scenes, prefabs, materials and
//! every other RON file. That is what [`references`] looks for and what renaming rewrites:
//! only whole quoted paths, so a name that happens to appear inside other text is left alone.

use std::path::{Path, PathBuf};

use crate::assets::{AssetEntry, AssetKind, classify, list_directory};
use crate::editor::Editor;
use crate::history::{self, Edit};

/// Files larger than this aren't read looking for references (no RON asset is this big).
const MAX_TEXT_FILE: u64 = 16 * 1024 * 1024;

/// An asset's path as other assets write it: relative to the asset directory, forward
/// slashes.
pub fn asset_reference(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

/// Every asset under `root` whose name contains each word of `query` (case aside), folders
/// included, up to `limit` of them, in directory order.
pub fn search(root: &Path, query: &str, limit: usize) -> Vec<AssetEntry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found = Vec::new();
    if words.is_empty() {
        return found;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = list_directory(&dir) else {
            continue;
        };
        for entry in entries.into_iter().rev() {
            if entry.kind == AssetKind::Folder {
                stack.push(entry.path.clone());
            }
            let name = entry.name.to_lowercase();
            if words.iter().all(|w| name.contains(w.as_str())) {
                found.push(entry);
            }
        }
    }
    found.sort_by(|a, b| {
        (a.kind != AssetKind::Folder, &a.path).cmp(&(b.kind != AssetKind::Folder, &b.path))
    });
    found.truncate(limit);
    found
}

/// The text files under `root` that name `reference` (an [`asset_reference`]) as a quoted
/// string.
pub fn references(root: &Path, reference: &str) -> Vec<PathBuf> {
    let quoted = format!("\"{reference}\"");
    let mut found = Vec::new();
    for file in text_files(root) {
        if std::fs::read_to_string(&file).is_ok_and(|text| text.contains(&quoted)) {
            found.push(file);
        }
    }
    found
}

/// The RON, TOML and JSON files under `root`, hidden folders left out.
fn text_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    let text = path
                        .extension()
                        .is_some_and(|e| e == "ron" || e == "toml" || e == "json");
                    let small = entry.metadata().is_ok_and(|m| m.len() <= MAX_TEXT_FILE);
                    if text && small {
                        files.push(path);
                    }
                }
                Err(_) => {}
            }
        }
    }
    files.sort();
    files
}

/// Splits a file name at its first dot, so `hero.character.ron` keeps `.character.ron`.
fn split_name(name: &str) -> (&str, &str) {
    match name.find('.') {
        Some(0) | None => (name, ""),
        Some(dot) => name.split_at(dot),
    }
}

/// A free name beside `path`: `crate (2).ron`, `crate (3).ron`, ...
fn free_name(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new(""));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, extension) = split_name(&name);
    let stem = match stem.rsplit_once(" (") {
        Some((base, rest)) if rest.trim_end_matches(')').parse::<u32>().is_ok() => base,
        _ => stem,
    };
    (2..)
        .map(|n| parent.join(format!("{stem} ({n}){extension}")))
        .find(|candidate| !candidate.exists())
        .expect("some number is free")
}

fn copy_recursively(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_recursively(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Copies an asset (or a folder) beside itself under a free name, and returns the copy.
pub fn duplicate(path: &Path) -> Result<PathBuf, String> {
    let copy = free_name(path);
    copy_recursively(path, &copy).map_err(|e| format!("cannot copy `{}`: {e}", path.display()))?;
    Ok(copy)
}

/// Makes a folder called "New Folder" (or "New Folder (2)", ...) in `dir`.
pub fn new_folder(dir: &Path) -> Result<PathBuf, String> {
    let first = dir.join("New Folder");
    let path = if first.exists() {
        free_name(&first)
    } else {
        first
    };
    std::fs::create_dir(&path).map_err(|e| format!("cannot create `{}`: {e}", path.display()))?;
    Ok(path)
}

/// Whether `name` can name a file: not empty, no separators, not only dots.
fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.trim_matches('.').is_empty()
}

/// What renaming an asset did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub path: PathBuf,
    /// Files on disk whose references were rewritten.
    pub updated: Vec<PathBuf>,
}

/// Renames an asset or a folder in place and rewrites every text file under `root` that
/// refers to it (or, for a folder, to anything in it), except the files in `skip` (the open
/// scene, which the editor updates itself so its unsaved edits aren't lost).
pub fn rename(root: &Path, path: &Path, name: &str, skip: &[PathBuf]) -> Result<Renamed, String> {
    if !valid_name(name) {
        return Err(format!("`{name}` can't name a file"));
    }
    let target = path.with_file_name(name.trim());
    if target == path {
        return Ok(Renamed {
            path: target,
            updated: Vec::new(),
        });
    }
    if target.exists() {
        return Err(format!("`{}` already exists", target.display()));
    }
    let (Some(old), Some(new)) = (asset_reference(root, path), asset_reference(root, &target))
    else {
        return Err("only assets inside the asset directory can be renamed here".into());
    };
    std::fs::rename(path, &target)
        .map_err(|e| format!("cannot rename `{}`: {e}", path.display()))?;
    let mut updated = Vec::new();
    for file in text_files(root) {
        if skip.contains(&file) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let rewritten = rewrite_references(&text, &old, &new);
        if rewritten != text {
            std::fs::write(&file, rewritten)
                .map_err(|e| format!("cannot update `{}`: {e}", file.display()))?;
            updated.push(file);
        }
    }
    Ok(Renamed {
        path: target,
        updated,
    })
}

/// `text` with the quoted reference `old` (and, for a folder, references to what is inside
/// it) replaced by `new`.
pub fn rewrite_references(text: &str, old: &str, new: &str) -> String {
    text.replace(&format!("\"{old}\""), &format!("\"{new}\""))
        .replace(&format!("\"{old}/"), &format!("\"{new}/"))
}

/// Moves an asset (or a folder) into `trash`, under a folder named for the moment, and
/// returns where it went. Nothing is deleted: the file can be moved back.
pub fn move_to_trash(root: &Path, path: &Path, trash: &Path) -> Result<PathBuf, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "only assets inside the asset directory can be deleted here".to_owned())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let target = trash.join(stamp.to_string()).join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    std::fs::rename(path, &target)
        .or_else(|_| copy_recursively(path, &target).and_then(|()| remove(path)))
        .map_err(|e| format!("cannot move `{}` to the trash: {e}", path.display()))?;
    Ok(target)
}

fn remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

impl Editor {
    /// Where the content browser puts what it deletes: `.ackee/trash` in the project, or
    /// beside the asset directory without one.
    pub fn trash_dir(&self) -> PathBuf {
        match self.project() {
            Some(project) => project.dir.join(".ackee").join("trash"),
            None => self.asset_root().join(".ackee").join("trash"),
        }
    }

    /// Renames an asset and everything that refers to it: files on disk, and the open scene
    /// in memory (as one undo step, so its unsaved edits stay and saving writes the new
    /// name).
    pub fn rename_asset(&mut self, path: &Path, name: &str) -> Result<Renamed, String> {
        let root = self.asset_root().to_path_buf();
        let old = asset_reference(&root, path);
        let skip: Vec<PathBuf> = self
            .scene_path()
            .map(Path::to_path_buf)
            .into_iter()
            .collect();
        let renamed = rename(&root, path, name, &skip)?;
        if let (Some(old), Some(new)) = (old, asset_reference(&root, &renamed.path))
            && self.is_editing()
        {
            self.update_references(&old, &new)?;
        }
        Ok(renamed)
    }

    /// Rewrites the open scene's references from `old` to `new`, one undo step.
    fn update_references(&mut self, old: &str, new: &str) -> Result<(), String> {
        let mut edits = Vec::new();
        for index in 0..self.document().entities.len() {
            let before = self.document().entities[index].clone();
            let text = ron::to_string(&before).map_err(|e| e.to_string())?;
            let rewritten = rewrite_references(&text, old, new);
            if rewritten == text {
                continue;
            }
            let after = ron::from_str(&rewritten).map_err(|e| e.to_string())?;
            edits.push(Edit::Entity {
                path: vec![index],
                before,
                after,
            });
        }
        if edits.is_empty() {
            return Ok(());
        }
        self.perform_batch(edits, "Update References", None)?;
        self.history.seal();
        Ok(())
    }

    /// How many entities of the open scene refer to an asset (an [`asset_reference`]).
    pub fn scene_references(&self, reference: &str) -> usize {
        let quoted = format!("\"{reference}\"");
        let count = |desc: &ackee_engine::scene::format::EntityDesc| {
            ron::to_string(desc).is_ok_and(|text| text.contains(&quoted))
        };
        (0..self.document().entities.len())
            .filter(|&i| history::entity_at(self.document(), &[i]).is_some_and(count))
            .count()
    }
}

/// Whether an asset is one a scene can refer to by path (everything but folders).
pub fn is_referable(path: &Path) -> bool {
    classify(path) != AssetKind::Folder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_at_the_first_dot() {
        assert_eq!(split_name("hero.character.ron"), ("hero", ".character.ron"));
        assert_eq!(split_name("README"), ("README", ""));
        assert_eq!(split_name(".hidden"), (".hidden", ""));
    }

    #[test]
    fn references_are_rewritten_whole() {
        let text = r#"(mesh: Gltf("models/robot.gltf"), note: "models/robot.gltf.bak", dir: "models/robot.gltf/x")"#;
        let rewritten = rewrite_references(text, "models/robot.gltf", "models/bot.gltf");
        assert_eq!(
            rewritten,
            r#"(mesh: Gltf("models/bot.gltf"), note: "models/robot.gltf.bak", dir: "models/bot.gltf/x")"#
        );
        assert!(valid_name("crate (2).ron"));
        assert!(!valid_name("a/b.ron"));
        assert!(!valid_name(".."));
    }
}

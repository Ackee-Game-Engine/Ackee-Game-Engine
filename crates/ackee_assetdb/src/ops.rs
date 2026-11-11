//! What renaming, moving, fixing redirects and assigning ids do to files, worked out as a
//! plan before anything is touched: the editor turns a plan into one undo step, `ackee assets`
//! applies it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::id::AssetId;
use crate::meta::{self, AssetMeta, META_SUFFIX, REDIRECT_SUFFIX};
use crate::refs;
use crate::registry::{Redirect, Registry, Resolution, name_of, walk};

/// One text file written or removed by a plan. Paths are asset names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// What is there before the change (after the plan's moves); `None` if nothing is.
    pub before: Option<String>,
    /// What is there after; `None` removes it.
    pub after: Option<String>,
}

/// A rename or a move: files moved, then text files written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovePlan {
    /// Every file moved, old name to new: the assets, their side-cars, a folder's contents.
    pub moves: Vec<(String, String)>,
    /// The assets that moved (side-cars left out), old name to new.
    pub renamed: Vec<(String, String)>,
    /// Text written after the moves: references rewritten, ids written, redirects left.
    pub changes: Vec<FileChange>,
}

impl MovePlan {
    /// The files whose references were rewritten (redirects and side-cars left out).
    pub fn updated(&self) -> Vec<String> {
        self.changes
            .iter()
            .filter(|c| c.after.is_some() && !meta::is_bookkeeping(&c.path))
            .map(|c| c.path.clone())
            .collect()
    }
}

/// Plans moving the asset or folder `from` to `to` (asset names). `skip` lists files whose
/// references the caller rewrites itself (the editor's open scene), which the plan leaves.
pub fn plan_move(
    registry: &Registry,
    from: &str,
    to: &str,
    skip: &[String],
) -> Result<MovePlan, String> {
    let from = refs::normalize(from).ok_or("an asset needs a name")?;
    let to = refs::normalize(to).ok_or("an asset needs a name")?;
    if from == to {
        return Ok(MovePlan::default());
    }
    if to.starts_with(&format!("{from}/")) {
        return Err(format!("`{from}` cannot be moved inside itself"));
    }
    let root = &registry.root;
    let folder = root.join(&from).is_dir();
    // The files to move: a folder's every file, or an asset and its side-cars.
    let mut moved: Vec<String> = Vec::new();
    if folder {
        for (name, _, _) in walk(&root.join(&from)).map_err(|e| e.to_string())? {
            moved.push(format!("{from}/{name}"));
        }
    } else {
        if registry.get(&from).is_none() {
            return Err(format!("`{from}` is not an asset"));
        }
        moved.push(from.clone());
        let prefix = format!("{from}.");
        let file_name = from.rsplit('/').next().unwrap_or(&from);
        let dir = root.join(refs::folder_of(&from));
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut side: Vec<String> = entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(&format!("{file_name}.")))
                .map(|n| match refs::folder_of(&from) {
                    "" => n,
                    folder => format!("{folder}/{n}"),
                })
                .filter(|n| n.starts_with(&prefix) && !n.ends_with(REDIRECT_SUFFIX))
                .collect();
            side.sort();
            moved.extend(side);
        }
    }
    let rename = |name: &str| -> Option<String> {
        if name == from {
            Some(to.clone())
        } else {
            name.strip_prefix(&format!("{from}/"))
                .map(|rest| format!("{to}/{rest}"))
                .or_else(|| {
                    (!folder)
                        .then(|| name.strip_prefix(&format!("{from}.")))
                        .flatten()
                        .map(|rest| format!("{to}.{rest}"))
                })
        }
    };
    let mut plan = MovePlan::default();
    let mut changes: BTreeMap<String, FileChange> = BTreeMap::new();
    for old in &moved {
        let new = rename(old).expect("every moved file is under `from`");
        let target = root.join(&new);
        let redirect_there = new.ends_with(REDIRECT_SUFFIX);
        if target.exists() {
            return Err(format!("`{new}` already exists"));
        }
        if !redirect_there && root.join(meta::redirect_path(Path::new(&new))).exists() {
            // A redirect at the new name is a rename coming back: the asset replaces it.
            let path = format!("{new}{REDIRECT_SUFFIX}");
            changes.insert(
                path.clone(),
                FileChange {
                    before: std::fs::read_to_string(root.join(&path)).ok(),
                    after: None,
                    path,
                },
            );
        }
        plan.moves.push((old.clone(), new.clone()));
        if registry.get(old).is_some() && registry.owner(old).is_none_or(|o| !moved.contains(&o)) {
            plan.renamed.push((old.clone(), new));
        }
    }
    let moved_set: BTreeSet<&String> = moved.iter().collect();
    let exists = |name: &str| registry.get(name).is_some() || root.join(name).is_dir();

    // Who to rewrite: everything that names a moved asset (or the folder), and the moved text
    // files themselves, whose relative references may now be wrong.
    let mut candidates: BTreeSet<String> = BTreeSet::new();
    for (old, _) in &plan.moves {
        for (dependent, _) in registry.dependents(old) {
            candidates.insert(dependent);
        }
        if crate::facts::is_text_type(old) {
            candidates.insert(old.clone());
        }
    }
    for record in registry.assets.values() {
        let names_it = record.refs.keys().any(|r| rename(r).is_some())
            || record.quoted.iter().any(|q| rename(&q.text).is_some());
        if names_it {
            candidates.insert(record.path.clone());
        }
    }
    for file in candidates {
        if skip.contains(&file) || meta::is_bookkeeping(&file) {
            continue;
        }
        let new_file = rename(&file).unwrap_or_else(|| file.clone());
        let Ok(text) = std::fs::read_to_string(root.join(&file)) else {
            continue;
        };
        let header = meta::header_len(text.as_bytes());
        let (body, _) = refs::rewrite_moved(&text[header..], &file, &new_file, &rename, &exists);
        let mut after = text[..header].to_owned() + &body;
        if meta::keeps_header(&file)
            && let Ok(Some(mut meta)) = meta::read_header(&text)
            && !meta.refs.is_empty()
        {
            meta.refs = meta
                .refs
                .into_iter()
                .map(|(path, id)| (rename(&path).unwrap_or(path), id))
                .collect();
            after = meta::with_header(&after, &meta);
        }
        if after != text {
            changes.insert(
                new_file.clone(),
                FileChange {
                    path: new_file,
                    before: Some(text),
                    after: Some(after),
                },
            );
        }
    }

    // Ids written where they were derived, so they survive the move.
    for (old, new) in &plan.renamed {
        let record = registry.get(old).expect("renamed files are assets");
        if record.id_stored {
            continue;
        }
        let mut meta = record.meta.clone();
        meta.id = Some(record.id);
        if meta::keeps_header(new) {
            let current = match changes.get(new) {
                Some(change) => change.after.clone().unwrap_or_default(),
                None => std::fs::read_to_string(root.join(old)).map_err(|e| e.to_string())?,
            };
            // Keep any refs the rewrite above already updated.
            if let Ok(Some(existing)) = meta::read_header(&current) {
                meta.refs = existing.refs;
            }
            let before = match changes.get(new) {
                Some(change) => change.before.clone(),
                None => Some(current.clone()),
            };
            changes.insert(
                new.clone(),
                FileChange {
                    path: new.clone(),
                    before,
                    after: Some(meta::with_header(&current, &meta)),
                },
            );
        } else {
            let side = format!("{new}{META_SUFFIX}");
            let before = moved_set
                .contains(&format!("{old}{META_SUFFIX}"))
                .then(|| std::fs::read_to_string(root.join(format!("{old}{META_SUFFIX}"))).ok())
                .flatten();
            changes.insert(
                side.clone(),
                FileChange {
                    path: side,
                    before,
                    after: Some(meta.to_ron()),
                },
            );
        }
    }

    // A redirect at each old name, and older redirects that led to it led on.
    for (old, new) in &plan.renamed {
        let id = registry.get(old).map(|r| r.id);
        let path = format!("{old}{REDIRECT_SUFFIX}");
        changes.insert(
            path.clone(),
            FileChange {
                path,
                before: None,
                after: Some(
                    Redirect {
                        to: new.clone(),
                        id,
                    }
                    .to_ron(),
                ),
            },
        );
    }
    for (at, redirect) in &registry.redirects {
        let Ok(redirect) = redirect else { continue };
        if let Some(new) = rename(&redirect.to) {
            let path = format!("{at}{REDIRECT_SUFFIX}");
            let path = rename(&path).unwrap_or(path);
            changes.insert(
                path.clone(),
                FileChange {
                    before: std::fs::read_to_string(root.join(format!("{at}{REDIRECT_SUFFIX}")))
                        .ok(),
                    after: Some(
                        Redirect {
                            to: new,
                            id: redirect.id,
                        }
                        .to_ron(),
                    ),
                    path,
                },
            );
        }
    }
    plan.changes = changes.into_values().collect();
    Ok(plan)
}

/// Carries out a plan on disk: the moves, then the writes. Not undoable; the editor makes an
/// undo step of the plan instead.
pub fn apply(root: &Path, plan: &MovePlan) -> Result<(), String> {
    for (old, new) in &plan.moves {
        move_file(root, old, new)?;
    }
    for change in &plan.changes {
        write_change(root, change)?;
    }
    Ok(())
}

/// Moves one file inside the asset root, making the folders it needs and taking away the
/// folders it leaves empty.
pub fn move_file(root: &Path, old: &str, new: &str) -> Result<(), String> {
    let from = root.join(old);
    let to = root.join(new);
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    std::fs::rename(&from, &to).map_err(|e| format!("cannot move `{old}` to `{new}`: {e}"))?;
    let mut dir = from.parent();
    while let Some(folder) = dir {
        if folder == root || !folder.starts_with(root) || std::fs::remove_dir(folder).is_err() {
            break;
        }
        dir = folder.parent();
    }
    Ok(())
}

/// Writes or removes one file of a plan.
pub fn write_change(root: &Path, change: &FileChange) -> Result<(), String> {
    let path = root.join(&change.path);
    match &change.after {
        Some(text) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
            }
            std::fs::write(&path, text).map_err(|e| format!("cannot write `{}`: {e}", change.path))
        }
        None => match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("cannot remove `{}`: {e}", change.path)),
        },
    }
}

/// What `fix-redirects` will do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixPlan {
    /// Asset files rewritten (asset names) and redirects removed, as changes.
    pub changes: Vec<FileChange>,
    /// Code files outside the asset root rewritten: path, before, after.
    pub code: Vec<(PathBuf, String, String)>,
    /// Redirects removed.
    pub removed: Vec<String>,
    /// Redirects kept because their chain leads nowhere, with why.
    pub kept: Vec<(String, String)>,
}

/// The source files of a project that may name assets as strings: Rust and C++ under it,
/// build output and hidden folders left out.
pub fn code_files(project: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![project.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !matches!(
                        name.as_str(),
                        "target" | "build" | "dist" | "node_modules" | "saves"
                    ) && !name.starts_with("build-")
                    {
                        stack.push(path);
                    }
                }
                Ok(_) => {
                    let code = path.extension().is_some_and(|e| {
                        matches!(
                            e.to_string_lossy().as_ref(),
                            "rs" | "cpp" | "cc" | "cxx" | "h" | "hpp"
                        )
                    });
                    if code {
                        out.push(path);
                    }
                }
                Err(_) => {}
            }
        }
    }
    out.sort();
    out
}

/// The quoted strings a project's code names: what "find unused" counts as used. A string that
/// builds a path (`format!("sounds/{name}.wav")`) comes back as a pattern, `sounds/*.wav`.
pub fn code_references(project: &Path) -> BTreeSet<String> {
    code_files(project)
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .flat_map(|text| refs::quoted_strings(&text))
        .filter_map(|q| refs::normalize(&placeholders_as_globs(&q.text)))
        .collect()
}

/// `{...}` placeholders as `*`: `prefabs/statue{i}.ron` is `prefabs/statue*.ron`.
fn placeholders_as_globs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '{' => {
                if depth == 0 {
                    out.push('*');
                }
                depth += 1;
            }
            '}' if depth > 0 => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Plans rewriting every reference to a redirected path -- in the asset directory and in the
/// project's code under `project` -- to where its redirects lead, and removing the redirects.
pub fn plan_fix_redirects(registry: &Registry, project: Option<&Path>) -> FixPlan {
    let mut plan = FixPlan::default();
    let mut targets: BTreeMap<String, String> = BTreeMap::new();
    for (at, redirect) in &registry.redirects {
        match (redirect, registry.resolve_path(at)) {
            (Err(error), _) => plan
                .kept
                .push((at.clone(), format!("does not read: {error}"))),
            (Ok(_), Resolution::Redirected { to }) => {
                targets.insert(at.clone(), to);
            }
            (Ok(redirect), Resolution::Missing) => plan.kept.push((
                at.clone(),
                format!("leads to `{}`, which is not there", redirect.to),
            )),
            (Ok(_), Resolution::Asset(_)) => {
                // An asset is back at the old path: the redirect is stale and simply goes.
                targets.insert(at.clone(), at.clone());
            }
        }
    }
    let map = |name: &str| targets.get(name).filter(|to| *to != name).cloned();
    let exists = |name: &str| registry.get(name).is_some();
    for record in registry.assets.values() {
        let names_one = record.quoted.iter().any(|q| {
            refs::candidates(&record.path, &q.text)
                .iter()
                .any(|c| map(c).is_some())
        }) || record.refs.keys().any(|r| map(r).is_some());
        if !names_one {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(registry.path_of(&record.path)) else {
            continue;
        };
        let header = meta::header_len(text.as_bytes());
        let (body, _) =
            refs::rewrite_moved(&text[header..], &record.path, &record.path, &map, &exists);
        let mut after = text[..header].to_owned() + &body;
        if meta::keeps_header(&record.path)
            && let Ok(Some(mut meta)) = meta::read_header(&text)
        {
            meta.refs = meta
                .refs
                .into_iter()
                .map(|(path, id)| (map(&path).unwrap_or(path), id))
                .collect();
            after = meta::with_header(&after, &meta);
        }
        if after != text {
            plan.changes.push(FileChange {
                path: record.path.clone(),
                before: Some(text),
                after: Some(after),
            });
        }
    }
    if let Some(project) = project {
        for file in code_files(project) {
            if file.starts_with(&registry.root) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let mut after = text.clone();
            for (from, to) in targets.iter().filter(|(from, to)| from != to) {
                after = after.replace(&format!("\"{from}\""), &format!("\"{to}\""));
            }
            if after != text {
                plan.code.push((file, text, after));
            }
        }
    }
    for at in targets.keys() {
        let path = format!("{at}{REDIRECT_SUFFIX}");
        plan.changes.push(FileChange {
            before: std::fs::read_to_string(registry.path_of(&path)).ok(),
            after: None,
            path,
        });
        plan.removed.push(at.clone());
    }
    plan
}

/// Carries out a fix-redirects plan.
pub fn apply_fix(root: &Path, plan: &FixPlan) -> Result<(), String> {
    for change in &plan.changes {
        write_change(root, change)?;
    }
    for (path, _, after) in &plan.code {
        std::fs::write(path, after)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(())
}

/// The meta an asset should have written: its id, and for a RON file the id of every asset its
/// body names (root-relative or relative), so the reference outlives a move.
pub fn meta_with_ids(registry: &Registry, path: &str) -> Option<AssetMeta> {
    let record = registry.get(path)?;
    let mut meta = record.meta.clone();
    meta.id = Some(record.id);
    if meta::keeps_header(path) {
        let mut ids = BTreeMap::new();
        for quoted in &record.quoted {
            if let Some(target) = refs::candidates(path, &quoted.text)
                .into_iter()
                .find(|c| registry.get(c).is_some())
                && target != path
            {
                ids.insert(target.clone(), registry.get(&target).expect("found").id);
            }
        }
        meta.refs = ids;
    }
    Some(meta)
}

/// Plans writing every asset's id (and every RON file's reference ids) where it is kept, for
/// the assets whose meta would change. `ackee assets assign-ids`.
pub fn plan_assign_ids(registry: &Registry) -> Vec<FileChange> {
    let mut changes = Vec::new();
    for record in registry.assets.values() {
        let Some(meta) = meta_with_ids(registry, &record.path) else {
            continue;
        };
        if meta == record.meta && record.id_stored {
            continue;
        }
        let Ok((file, after)) = meta::meta_write(&registry.path_of(&record.path), &meta) else {
            continue;
        };
        let before = std::fs::read_to_string(&file).ok();
        if before == after {
            continue;
        }
        changes.push(FileChange {
            path: name_of(&registry.root, &file),
            before,
            after,
        });
    }
    changes
}

/// The changes that give the assets in `paths` new meta: `change` edits each one's meta.
/// Several assets in one call are one undo step in the editor.
pub fn plan_meta_edit(
    registry: &Registry,
    paths: &[String],
    change: &dyn Fn(&mut AssetMeta),
) -> Result<Vec<FileChange>, String> {
    let mut out = Vec::new();
    for path in paths {
        let record = registry
            .get(path)
            .ok_or_else(|| format!("`{path}` is not an asset"))?;
        let mut meta = record.meta.clone();
        change(&mut meta);
        if meta == record.meta {
            continue;
        }
        // Meta written down keeps the id too, which may until now have been derived.
        meta.id.get_or_insert(record.id);
        let (file, after) = meta::meta_write(&registry.path_of(path), &meta)?;
        let before = std::fs::read_to_string(&file).ok();
        if before != after {
            out.push(FileChange {
                path: name_of(&registry.root, &file),
                before,
                after,
            });
        }
    }
    Ok(out)
}

/// The meta a copy of an asset should start with: everything but the id, so the copy is a
/// new asset rather than a second claim on the original's id.
pub fn forget_id(path: &Path) -> Result<(), String> {
    let name = path.to_string_lossy();
    if meta::keeps_header(&name) {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        if let Ok(Some(mut meta)) = meta::read_header(&text)
            && meta.id.take().is_some()
        {
            std::fs::write(path, meta::with_header(&text, &meta)).map_err(|e| e.to_string())?;
        }
    } else {
        let side = meta::meta_path(path);
        if let Ok(text) = std::fs::read_to_string(&side)
            && let Ok(mut meta) = AssetMeta::parse(&text)
            && meta.id.take().is_some()
        {
            let (_, after) = meta::meta_write(path, &meta)?;
            match after {
                Some(text) => std::fs::write(&side, text).map_err(|e| e.to_string())?,
                None => std::fs::remove_file(&side).map_err(|e| e.to_string())?,
            }
        }
    }
    Ok(())
}

/// An id an asset could be found by: written, or derived from where it is now.
pub fn id_of(registry: &Registry, path: &str) -> Option<AssetId> {
    registry.get(path).map(|r| r.id)
}

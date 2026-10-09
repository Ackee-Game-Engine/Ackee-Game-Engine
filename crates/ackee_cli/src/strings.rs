//! `ackee strings extract` (Phase 59d): gathers the string keys a project's code, graphs and
//! scenes ask for and adds the ones its default locale lacks, so translators have every key
//! in one file.

use std::path::{Path, PathBuf};

use ackee_engine::strings::{StringEntry, StringTable, extract_keys};
use ackee_project::Project;

/// Source files under `dir` worth reading for keys: code, graphs and scenes.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if !matches!(name, "target" | "build" | "dist" | ".git") {
                sources(&path, out);
            }
        } else if ["rs", "cpp", "cc", "cxx", "hpp", "h", "ron"]
            .iter()
            .any(|ext| name.ends_with(&format!(".{ext}")))
        {
            out.push(path);
        }
    }
}

/// Adds the keys found under the project's directory and asset directory to the default
/// locale's table (`strings/en.ron`, or the project's only one), each new one with its key as
/// its text. Returns the table's path and the keys added.
pub fn extract(project: &Project) -> Result<(PathBuf, Vec<String>), String> {
    let scene = project
        .scene_path()
        .ok_or("the project has no [game] scene, so no asset directory for strings")?;
    let assets = scene
        .parent()
        .ok_or("the scene has no directory")?
        .to_owned();
    let mut files = Vec::new();
    sources(&project.dir, &mut files);
    if !assets.starts_with(&project.dir) {
        sources(&assets, &mut files);
    }
    for graph in project.graph_modules() {
        sources(&graph.1, &mut files);
    }
    let mut keys: Vec<String> = Vec::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for key in extract_keys(&text) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    let tables = ackee_engine::strings::load_tables(&assets, &[]).map_err(|e| e.to_string())?;
    let locale = ackee_engine::strings::default_locale(&tables);
    let mut table = tables.get(&locale).cloned().unwrap_or_default();
    let added: Vec<String> = keys
        .into_iter()
        .filter(|key| !table.entries.contains_key(key))
        .collect();
    for key in &added {
        table
            .entries
            .insert(key.clone(), StringEntry::Text(key.clone()));
    }
    let path = assets
        .join(ackee_engine::strings::STRINGS_DIR)
        .join(format!("{locale}.ron"));
    if !added.is_empty() {
        std::fs::create_dir_all(path.parent().expect("a directory"))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&path, StringTable::to_ron(&table))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok((path, added))
}

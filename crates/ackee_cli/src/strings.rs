//! `ackee strings extract` (Phase 59d): gathers the string keys a project's code, graphs and
//! scenes ask for and adds the ones its default locale lacks, so translators have every key
//! in one file. `ackee strings export` and `import` (Phase 70f) hand a locale's table to
//! translators as gettext PO or XLIFF 2.0 and bring their work back.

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

/// The project's asset directory, where `strings/` is.
fn asset_dir(project: &Project) -> Result<PathBuf, String> {
    let scene = project
        .scene_path()
        .ok_or("the project has no [game] scene, so no asset directory for strings")?;
    Ok(scene
        .parent()
        .ok_or("the scene has no directory")?
        .to_owned())
}

/// The file formats translators get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exchange {
    Po,
    Xliff,
}

impl Exchange {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "po" => Ok(Self::Po),
            "xliff" | "xlf" => Ok(Self::Xliff),
            other => Err(format!("`{other}` is not a format; try po or xliff")),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Po => "po",
            Self::Xliff => "xlf",
        }
    }
}

/// Writes `locale`'s table as a file for translators (Phase 70f): every key of the default
/// locale's table, its text as the source and `locale`'s as the target where there is one.
/// Returns where it went and how many keys still want translating.
pub fn export(
    project: &Project,
    locale: &str,
    format: Exchange,
    out: Option<PathBuf>,
) -> Result<(PathBuf, usize), String> {
    use ackee_engine::scene::strings_exchange::{to_po, to_xliff};
    let assets = asset_dir(project)?;
    let tables = ackee_engine::strings::load_tables(&assets, &[locale.to_owned()])?;
    let source_locale = ackee_engine::strings::default_locale(&tables);
    let source = tables.get(&source_locale).cloned().unwrap_or_default();
    let locale = ackee_engine::scene::strings::normalize_locale(locale);
    let target = tables.get(&locale).cloned().unwrap_or_default();
    let text = match format {
        Exchange::Po => to_po(&source, &source_locale, &target, &locale),
        Exchange::Xliff => to_xliff(&source, &source_locale, &target, &locale),
    };
    let path = out.unwrap_or_else(|| {
        project
            .dir
            .join("translations")
            .join(format!("{locale}.{}", format.extension()))
    });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    let untranslated = source
        .entries
        .keys()
        .filter(|key| !target.entries.contains_key(*key))
        .count();
    Ok((path, untranslated))
}

/// Reads a translator's PO or XLIFF file (by its extension) into its locale's table,
/// `strings/<locale>.ron`: each translation it holds replaces the table's, and the table's
/// other keys stay. Returns the table's path and how many keys the file translated.
pub fn import(project: &Project, file: &Path) -> Result<(PathBuf, usize), String> {
    use ackee_engine::scene::strings_exchange::{from_po, from_xliff};
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let imported = match extension.as_str() {
        "po" | "pot" => from_po(&text),
        "xlf" | "xliff" => from_xliff(&text),
        other => Err(format!(
            "`.{other}` is not a translation file; ackee reads .po and .xlf"
        )),
    }
    .map_err(|e| format!("{}: {e}", file.display()))?;
    let assets = asset_dir(project)?;
    let locale = ackee_engine::scene::strings::normalize_locale(&imported.locale);
    let tables = ackee_engine::strings::load_tables(&assets, std::slice::from_ref(&locale))?;
    let mut table = tables.get(&locale).cloned().unwrap_or_default();
    let count = imported.table.entries.len();
    table.entries.extend(imported.table.entries);
    let path = assets
        .join(ackee_engine::strings::STRINGS_DIR)
        .join(format!("{locale}.ron"));
    std::fs::create_dir_all(path.parent().expect("a directory"))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(&path, StringTable::to_ron(&table))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, count))
}

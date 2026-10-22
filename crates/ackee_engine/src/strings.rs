//! A game's strings (Phase 59d): the tables in `strings/` under the asset directory, loaded
//! when the first scene spawns, in the locale the run was started in.

use std::path::Path;

use ackee_ecs::World;
pub use ackee_scene::strings::{
    PluralCategory, STRINGS_DIR, StringEntry, StringTable, Strings, extract_keys, fill,
    locale_from, plural_category,
};

/// The string tables under `asset_root` for these locales and, from loose files, every one
/// on disk: a pack has no listing, so a packaged game reads the tables it may need by name.
/// A table that does not parse is an error naming it.
pub fn load_tables(
    asset_root: &Path,
    wanted: &[String],
) -> Result<std::collections::BTreeMap<String, StringTable>, String> {
    let dir = asset_root.join(STRINGS_DIR);
    let mut names: Vec<String> = wanted.iter().map(|l| format!("{l}.ron")).collect();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        names.extend(
            entries
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .filter(|n| n.ends_with(".ron")),
        );
    }
    names.sort();
    names.dedup();
    let mut tables = std::collections::BTreeMap::new();
    for name in names {
        let path = dir.join(&name);
        if !ackee_vfs::is_file(&path) {
            continue;
        }
        let locale = name.trim_end_matches(".ron");
        let text =
            ackee_vfs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let table = StringTable::parse(&text).map_err(|e| format!("{STRINGS_DIR}/{name}: {e}"))?;
        tables.insert(ackee_scene::strings::normalize_locale(locale), table);
    }
    Ok(tables)
}

/// The project's own locale: `en` when it has an English table, else its first table's.
pub fn default_locale(tables: &std::collections::BTreeMap<String, StringTable>) -> String {
    if tables.contains_key("en") || tables.is_empty() {
        "en".into()
    } else {
        tables.keys().next().cloned().unwrap_or_else(|| "en".into())
    }
}

/// Loads the strings once per run: the tables beside the scene, the locale from the command
/// line or the environment (`ACKEE_LOCALE` first, for tests and the parity runs), and the
/// project's default as the last resort.
pub fn install(world: &mut World, asset_root: &Path) {
    if world.resource::<Strings>().is_some() {
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    let asked = std::env::var("ACKEE_LOCALE")
        .ok()
        .filter(|l| !l.is_empty())
        .map(|l| ackee_scene::strings::normalize_locale(&l))
        .or_else(|| locale_from(&args, |name| std::env::var(name).ok()));
    let mut wanted = vec!["en".to_owned()];
    if let Some(locale) = &asked {
        wanted.push(locale.clone());
        wanted.push(ackee_scene::strings::language_of(locale));
    }
    let tables = match load_tables(asset_root, &wanted) {
        Ok(tables) => tables,
        Err(error) => {
            ackee_core::log::error!(%error, "string table not loaded");
            Default::default()
        }
    };
    let default_locale = default_locale(&tables);
    let locale = asked.unwrap_or_else(|| default_locale.clone());
    world.insert_resource(Strings {
        tables,
        locale,
        default_locale,
        missing: Default::default(),
    });
}

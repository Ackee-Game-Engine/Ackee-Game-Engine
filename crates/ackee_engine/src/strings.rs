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
    let asked = ackee_core::cvar::text_given("core.locale")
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
    // The UI's fonts by locale follow the run's locale (Phase 70b).
    if let Some(fonts) = world.resource_mut::<ackee_render::text::UiFonts>() {
        fonts.set_locale(&locale);
    }
    world.insert_resource(Strings {
        tables,
        locale,
        default_locale,
        missing: Default::default(),
    });
}

/// The file beside a game's saves that keeps the locale gameplay last switched to on this
/// machine, so the startup splash, drawn before any gameplay runs, is in the language the game
/// will be in. Nothing else reads it: a run's strings start as [`install`] says.
pub const LAST_LOCALE_FILE: &str = "last_locale.txt";

/// The locale a run's startup splash is in: the `core.locale` console variable or `--locale`
/// as [`install`] takes them, else the one gameplay last switched to on this machine
/// ([`LAST_LOCALE_FILE`] in `save_dir`), else Steam's `-language` or the environment's.
pub fn startup_locale(save_dir: Option<&Path>) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let given = ackee_core::cvar::text_given("core.locale").or_else(|| {
        args.windows(2)
            .find(|pair| pair[0] == "--locale")
            .map(|pair| pair[1].clone())
    });
    let remembered = || {
        let text = std::fs::read_to_string(save_dir?.join(LAST_LOCALE_FILE)).ok()?;
        Some(text.trim().to_owned()).filter(|l| !l.is_empty())
    };
    given
        .or_else(remembered)
        .map(|l| ackee_scene::strings::normalize_locale(&l))
        .or_else(|| locale_from(&args, |name| std::env::var(name).ok()))
}

/// `key` from the string tables under `asset_root`, in [`startup_locale`]'s language (through
/// its language and the project's default, as every lookup goes), or `key` itself where no
/// table has it: the startup splash's line, read before the first scene loads its strings.
pub fn startup_text(asset_root: &Path, save_dir: Option<&Path>, key: &str) -> String {
    let asked = startup_locale(save_dir);
    let mut wanted = vec!["en".to_owned()];
    if let Some(locale) = &asked {
        wanted.push(locale.clone());
        wanted.push(ackee_scene::strings::language_of(locale));
    }
    let tables = match load_tables(asset_root, &wanted) {
        Ok(tables) => tables,
        Err(error) => {
            ackee_core::log::warn!(%error, "the splash's text is not translated");
            return key.to_owned();
        }
    };
    let default_locale = default_locale(&tables);
    let mut strings = Strings {
        locale: asked.unwrap_or_else(|| default_locale.clone()),
        tables,
        default_locale,
        missing: Default::default(),
    };
    strings.get(key, &[])
}

/// Keeps `locale` in [`LAST_LOCALE_FILE`] for the next start's splash, where it changed.
fn remember_locale(save_dir: &Path, locale: &str) {
    let path = save_dir.join(LAST_LOCALE_FILE);
    if std::fs::read_to_string(&path).is_ok_and(|had| had.trim() == locale) {
        return;
    }
    let written = std::fs::create_dir_all(save_dir).and_then(|()| std::fs::write(&path, locale));
    if let Err(error) = written {
        ackee_core::log::warn!(path = %path.display(), %error, "cannot keep the locale for the splash");
    }
}

/// Switches the running game to `locale` (Phase 70f): its tables (and its language's) are
/// loaded if they were not, every string from the next lookup on is in it, and the UI's fonts
/// by locale follow it. The pseudo-locale (`qps-ploc`) needs no table. A locale with no table
/// of its own falls back as a lookup does, through its language to the project's default.
pub fn set_locale(world: &mut World, locale: &str) {
    let (root, save_dir) = world
        .resource::<crate::game::GameAssets>()
        .map(|assets| (assets.root.clone(), assets.save_dir.clone()))
        .unzip();
    let Some(strings) = world.resource_mut::<Strings>() else {
        return;
    };
    strings.set_locale(locale);
    let locale = strings.locale.clone();
    if let Some(save_dir) = &save_dir
        && locale != ackee_scene::strings::PSEUDO_LOCALE
    {
        remember_locale(save_dir, &locale);
    }
    if locale != ackee_scene::strings::PSEUDO_LOCALE
        && let Some(root) = root
    {
        let wanted = [locale.clone(), ackee_scene::strings::language_of(&locale)];
        let missing: Vec<String> = wanted
            .into_iter()
            .filter(|l| !strings.tables.contains_key(l))
            .collect();
        if !missing.is_empty() {
            match load_tables(&root, &missing) {
                Ok(tables) => {
                    for (name, table) in tables {
                        strings.tables.entry(name).or_insert(table);
                    }
                }
                Err(error) => ackee_core::log::error!(%error, "string table not loaded"),
            }
        }
    }
    if let Some(fonts) = world.resource_mut::<ackee_render::text::UiFonts>() {
        fonts.set_locale(&locale);
    }
}

/// The engine's side of ABI 1.51's `locale_set` (Phase 70f): [`set_locale`], which loads the
/// locale's tables from the game's files.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineText;

impl ackee_script_host::TextApi for EngineText {
    fn set_locale(&self, world: &mut World, locale: &str) -> bool {
        if world.resource::<Strings>().is_none() {
            return false;
        }
        set_locale(world, locale);
        true
    }
}

/// Gives `host` the bridge, unless something has already installed one.
pub fn install_bridge(host: &mut ackee_script_host::ScriptHost) {
    if host.text_api().is_none() {
        host.set_text_api(Some(Box::new(EngineText)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_splash_text_is_in_the_locale_gameplay_last_chose() {
        let dir = std::env::temp_dir().join(format!("ackee-splash-locale-{}", std::process::id()));
        let saves = dir.join("saves");
        std::fs::create_dir_all(dir.join(STRINGS_DIR)).unwrap();
        std::fs::write(dir.join("strings/en.ron"), "{ \"Wait\": \"Wait\" }").unwrap();
        std::fs::write(dir.join("strings/de.ron"), "{ \"Wait\": \"Warte\" }").unwrap();
        let mut world = World::new();
        world.insert_resource(crate::game::GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: saves.clone(),
        });
        install(&mut world, &dir);
        // Nothing chosen yet: the default locale's text, and a key no table has as written.
        let _ = std::fs::remove_file(saves.join(LAST_LOCALE_FILE));
        if startup_locale(Some(&saves)).is_none() {
            assert_eq!(startup_text(&dir, Some(&saves), "Wait"), "Wait");
        }
        assert_eq!(startup_text(&dir, Some(&saves), "Gone"), "Gone");
        // Gameplay switches to German: the next start's splash is in German.
        set_locale(&mut world, "de");
        assert_eq!(
            std::fs::read_to_string(saves.join(LAST_LOCALE_FILE)).unwrap(),
            "de"
        );
        let given = ackee_core::cvar::text_given("core.locale").is_some()
            || std::env::args().any(|a| a == "--locale");
        if !given {
            assert_eq!(startup_text(&dir, Some(&saves), "Wait"), "Warte");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn switching_language_while_running_loads_its_table_and_moves_the_fonts() {
        let dir = std::env::temp_dir().join(format!("ackee-strings-switch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(STRINGS_DIR)).unwrap();
        std::fs::write(dir.join("strings/en.ron"), "{ \"go\": \"Go\" }").unwrap();
        let mut world = World::new();
        world.insert_resource(crate::game::GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        });
        world.insert_resource(ackee_render::text::UiFonts::default());
        install(&mut world, &dir);
        // A table written after the run started is found when the run switches to it.
        std::fs::write(
            dir.join("strings/ja.ron"),
            "{ \"go\": \"\u{884C}\u{3051}\" }",
        )
        .unwrap();
        set_locale(&mut world, "ja-JP");
        let strings = world.resource_mut::<Strings>().unwrap();
        assert_eq!(strings.locale, "ja-JP");
        assert_eq!(strings.get("go", &[]), "\u{884C}\u{3051}");
        assert_eq!(
            world
                .resource::<ackee_render::text::UiFonts>()
                .unwrap()
                .locale(),
            "ja-JP"
        );
        set_locale(&mut world, "qps-ploc");
        let strings = world.resource_mut::<Strings>().unwrap();
        assert_eq!(strings.get("go", &[]), "[\u{11C}\u{F6}]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_script_bridge_switches_the_language_and_loads_its_table() {
        use ackee_script_host::TextApi;
        let mut world = World::new();
        assert!(
            !EngineText.set_locale(&mut world, "de"),
            "a game without strings has no language to switch"
        );
        let dir = std::env::temp_dir().join(format!("ackee-strings-bridge-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(STRINGS_DIR)).unwrap();
        std::fs::write(dir.join("strings/en.ron"), r#"{ "go": "Go" }"#).unwrap();
        world.insert_resource(crate::game::GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        });
        install(&mut world, &dir);
        std::fs::write(dir.join("strings/de.ron"), r#"{ "go": "Los" }"#).unwrap();
        assert!(EngineText.set_locale(&mut world, "de-AT"));
        let strings = world.resource_mut::<Strings>().unwrap();
        assert_eq!(strings.locale, "de-AT");
        assert_eq!(
            strings.get("go", &[]),
            "Los",
            "through the language's table"
        );
        let mut host = ackee_script_host::ScriptHost::new();
        crate::character_api::install(&mut host);
        assert!(
            host.text_api().is_some(),
            "every engine host has the bridge"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

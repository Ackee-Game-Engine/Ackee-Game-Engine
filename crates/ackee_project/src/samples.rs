//! The engine's samples, as a list: what `ackee samples`, the editor's Templates & Samples
//! panel and the Ackee Launcher's Samples page all show (Phase 93b).
//!
//! A sample is a folder under `samples/` with an `ackee.toml`, named `<name>_<language>`
//! (`blaster_rust`, `blaster_cpp`, `doors_graph`). The folders of one name are one sample in
//! several languages. The starter templates (`starter_*`) are `ackee new --template`'s, and are
//! not samples.

use std::path::{Path, PathBuf};

use crate::{Language, MANIFEST_FILE};

/// One sample, in every language it is written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// The folder's name without its language: `blaster`.
    pub name: String,
    /// What to call it: its `[project] title` or its window's title, without the language the
    /// samples put in brackets after it; the name where it has neither.
    pub title: String,
    /// Its `[project] description`; empty where it has none.
    pub description: String,
    /// The languages it is in and each one's folder, C++ first, then Rust, then graphs.
    pub languages: Vec<(Language, PathBuf)>,
    /// A picture of it: `thumbnail.png` in any of its folders.
    pub picture: Option<PathBuf>,
}

/// The language a sample folder's name ends in, and the name before it.
fn split_language(folder: &str) -> Option<(&str, Language)> {
    match folder.rsplit_once('_')? {
        (name, "cpp") => Some((name, Language::Cpp)),
        (name, "rust") => Some((name, Language::Rust)),
        (name, "graph") => Some((name, Language::Graph)),
        _ => None,
    }
}

fn language_order(language: Language) -> u8 {
    match language {
        Language::Cpp => 0,
        Language::Rust => 1,
        Language::Graph => 2,
    }
}

/// The samples of the engine at `engine_root`, by name. An engine with no `samples` folder has
/// none.
pub fn list(engine_root: &Path) -> Vec<Sample> {
    let samples = engine_root.join("samples");
    let Ok(entries) = std::fs::read_dir(&samples) else {
        return Vec::new();
    };
    let mut folders: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join(MANIFEST_FILE).is_file())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .collect();
    folders.sort();

    let mut out: Vec<Sample> = Vec::new();
    for folder in folders {
        let Some((name, language)) = split_language(&folder) else {
            continue;
        };
        if name.starts_with("starter_") {
            continue;
        }
        let dir = samples.join(&folder);
        let (title, description) = describe(&dir, language);
        let picture = Some(dir.join("thumbnail.png")).filter(|path| path.is_file());
        match out.iter_mut().find(|sample| sample.name == name) {
            Some(sample) => {
                sample.languages.push((language, dir));
                if sample.description.is_empty() {
                    sample.description = description;
                }
                if sample.picture.is_none() {
                    sample.picture = picture;
                }
            }
            None => out.push(Sample {
                name: name.to_owned(),
                title: title.unwrap_or_else(|| name.to_owned()),
                description,
                languages: vec![(language, dir)],
                picture,
            }),
        }
    }
    for sample in &mut out {
        sample
            .languages
            .sort_by_key(|(language, _)| language_order(*language));
    }
    out
}

/// A sample folder's title and description, read from its manifest without judging the rest
/// of it: a list must not lose a sample because one of its settings is new.
fn describe(dir: &Path, language: Language) -> (Option<String>, String) {
    let manifest: toml::Table = std::fs::read_to_string(dir.join(MANIFEST_FILE))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    let text = |section: &str, key: &str| {
        manifest
            .get(section)
            .and_then(|section| section.get(key))
            .and_then(toml::Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let title = text("project", "title")
        .or_else(|| text("window", "title"))
        .map(|title| without_language(&title, language));
    (title, text("project", "description").unwrap_or_default())
}

/// `Ackee Blaster (Rust)` as `Ackee Blaster`: the samples say their language in their window
/// titles, and a list says it beside them.
fn without_language(title: &str, language: Language) -> String {
    let suffix = format!("({})", language.display_name());
    title
        .strip_suffix(&suffix)
        .map_or(title, str::trim_end)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(root: &Path, folder: &str, manifest: &str) {
        let dir = root.join("samples").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
    }

    #[test]
    fn folders_of_one_name_are_one_sample() {
        let root =
            std::env::temp_dir().join(format!("ackee_project_samples_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(list(&root).is_empty(), "no samples folder, no samples");

        sample(
            &root,
            "blaster_rust",
            "[project]\nname = \"blaster_rust\"\nlanguage = \"rust\"\n\
             [window]\ntitle = \"Ackee Blaster (Rust)\"\n",
        );
        sample(
            &root,
            "blaster_cpp",
            "[project]\nname = \"blaster_cpp\"\nlanguage = \"cpp\"\n\
             description = \"Fly and shoot rocks.\"\n[window]\ntitle = \"Ackee Blaster (C++)\"\n",
        );
        sample(
            &root,
            "doors_graph",
            "[project]\nname = \"doors\"\nlanguage = \"graph\"\ntitle = \"Doors\"\n\
             [future]\nunknown = true\n",
        );
        sample(&root, "plain_rust", "[project]\nname = \"plain_rust\"\n");
        // Not samples: a template, an asset folder, a folder with no language, and a folder
        // with no manifest.
        sample(&root, "starter_fps_rust", "[project]\nname = \"s\"\n");
        sample(&root, "blaster_assets", "[project]\nname = \"a\"\n");
        sample(&root, "tools", "[project]\nname = \"t\"\n");
        std::fs::create_dir_all(root.join("samples/empty_rust")).unwrap();
        std::fs::write(root.join("samples/blaster_rust/thumbnail.png"), "").unwrap();

        let samples = list(&root);
        let names: Vec<&str> = samples.iter().map(|sample| sample.name.as_str()).collect();
        assert_eq!(names, ["blaster", "doors", "plain"]);

        let blaster = &samples[0];
        assert_eq!(blaster.title, "Ackee Blaster", "without its language");
        assert_eq!(
            blaster.description, "Fly and shoot rocks.",
            "from whichever folder says"
        );
        assert_eq!(
            blaster
                .languages
                .iter()
                .map(|(language, _)| *language)
                .collect::<Vec<_>>(),
            [Language::Cpp, Language::Rust]
        );
        assert_eq!(
            blaster.languages[1].1,
            root.join("samples").join("blaster_rust")
        );
        assert_eq!(
            blaster.picture,
            Some(root.join("samples/blaster_rust/thumbnail.png"))
        );

        assert_eq!(samples[1].title, "Doors");
        assert_eq!(samples[1].languages[0].0, Language::Graph);
        assert_eq!(samples[2].title, "plain", "the name where nothing says");
        assert_eq!(samples[2].picture, None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_title_loses_only_its_own_language() {
        assert_eq!(
            without_language("Ackee Blaster (Rust)", Language::Rust),
            "Ackee Blaster"
        );
        assert_eq!(
            without_language("Ackee Blaster (C++)", Language::Cpp),
            "Ackee Blaster"
        );
        assert_eq!(
            without_language("Ackee Blaster (C++)", Language::Rust),
            "Ackee Blaster (C++)"
        );
        assert_eq!(without_language("Doors", Language::Graph), "Doors");
    }
}

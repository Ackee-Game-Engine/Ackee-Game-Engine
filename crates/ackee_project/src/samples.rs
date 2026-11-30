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

/// What [`copy`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    /// The folder made: `<parent>/<name>`.
    pub dir: PathBuf,
    /// The project in it: `<parent>/<name>/<sample>_<language>`.
    pub project: PathBuf,
    /// Every folder of the engine's `samples` that was copied into `dir`, the project first.
    pub folders: Vec<String>,
}

fn language_suffix(language: Language) -> &'static str {
    match language {
        Language::Cpp => "cpp",
        Language::Rust => "rust",
        Language::Graph => "graph",
    }
}

/// Copies the sample `sample` in `language` out of the engine at `engine_root` into
/// `<parent>/<name>`, as a project that builds on its own.
///
/// A sample reaches beside itself: its scene and its assets are in a folder shared by its
/// languages (`../blaster_assets/`), named from its manifest, its build files and its sources
/// alike. So the copy keeps the layout the sample has. The project and every sample folder it
/// names are copied side by side into the new folder, and no path between them changes:
///
/// ```text
/// <parent>/<name>/blaster_rust/      the project: open this one
/// <parent>/<name>/blaster_assets/    what it reaches for
/// ```
///
/// Only how the project finds the engine is rewritten: a Rust sample's `Cargo.toml`, which
/// takes everything from the engine's workspace, becomes a standalone one with the SDK by
/// path, and a C++ sample's `find_package` names the engine's folder.
pub fn copy(
    engine_root: &Path,
    sample: &str,
    language: Language,
    parent: &Path,
    name: &str,
) -> Result<Copied, String> {
    let samples = engine_root.join("samples");
    let folder = format!("{sample}_{}", language_suffix(language));
    if !samples.join(&folder).join(MANIFEST_FILE).is_file() {
        return Err(format!(
            "the engine at `{}` has no sample `{sample}` in {}",
            engine_root.display(),
            language.display_name()
        ));
    }
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.starts_with('.') {
        return Err(format!("`{name}` is not a folder name"));
    }
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    let dir = crate::normalize(parent)
        .map_err(|e| e.to_string())?
        .join(name);
    if dir.exists() {
        return Err(format!("`{}` already exists", dir.display()));
    }

    // The project, then every sample folder it names, then every one those name.
    let mut folders = vec![folder.clone()];
    let mut next = 0;
    while next < folders.len() {
        let mut named = Vec::new();
        visit(&samples.join(&folders[next]), &mut |path| {
            if is_text(path)
                && let Ok(text) = std::fs::read_to_string(path)
            {
                named.extend(siblings_named(&text, &samples));
            }
        });
        for sibling in named {
            if !folders.contains(&sibling) {
                folders.push(sibling);
            }
        }
        next += 1;
    }
    for folder in &folders {
        copy_tree(&samples.join(folder), &dir.join(folder))?;
    }

    let project = dir.join(&folder);
    let engine = engine_root.to_string_lossy().replace('\\', "/");
    match language {
        Language::Rust => {
            let path = project.join("Cargo.toml");
            let cargo = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let workspace = std::fs::read_to_string(engine_root.join("Cargo.toml"))
                .map_err(|e| format!("the engine's `Cargo.toml`: {e}"))?;
            let standalone = standalone_cargo(&cargo, &workspace, &engine)?;
            std::fs::write(&path, standalone).map_err(|e| e.to_string())?;
        }
        Language::Cpp => {
            let path = project.join("CMakeLists.txt");
            let cmake = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let cmake = cmake.replace(
                "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp",
                &format!("{engine}/sdk/cpp"),
            );
            std::fs::write(&path, cmake).map_err(|e| e.to_string())?;
        }
        Language::Graph => {}
    }
    std::fs::write(
        project.join(".gitignore"),
        crate::starter::gitignore(language),
    )
    .map_err(|e| e.to_string())?;
    Ok(Copied {
        dir,
        project,
        folders,
    })
}

/// Folders of a sample that are builds or per-user state, never copied.
const SKIPPED: &[&str] = &[
    "target",
    "build",
    "build-release",
    "build-static",
    "dist",
    "saves",
    ".ackee",
    ".vs",
    ".vscode",
];

/// Files that may name another sample folder.
fn is_text(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("rs" | "cpp" | "hpp" | "h" | "cppm" | "ron" | "toml" | "txt" | "json")
    )
}

/// Calls `each` with every file under `dir`, outside the folders that are never copied.
fn visit(dir: &Path, each: &mut dyn FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let skipped = entry
                .file_name()
                .to_str()
                .is_some_and(|name| SKIPPED.contains(&name));
            if !skipped {
                visit(&path, each);
            }
        } else {
            each(&path);
        }
    }
}

/// The folders of `samples` that `text` reaches for as `../<folder>/`.
fn siblings_named(text: &str, samples: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("../") {
        rest = &rest[at + 3..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let folder = &rest[..end];
        if !folder.is_empty()
            && rest[end..].starts_with('/')
            && !found.iter().any(|known| known == folder)
            && samples.join(folder).is_dir()
        {
            found.push(folder.to_owned());
        }
    }
    found
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("cannot create `{}`: {e}", to.display()))?;
    let entries =
        std::fs::read_dir(from).map_err(|e| format!("cannot read `{}`: {e}", from.display()))?;
    for entry in entries.flatten() {
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if source.is_dir() {
            let skipped = entry
                .file_name()
                .to_str()
                .is_some_and(|name| SKIPPED.contains(&name));
            if !skipped {
                copy_tree(&source, &target)?;
            }
        } else {
            std::fs::copy(&source, &target)
                .map_err(|e| format!("cannot copy `{}`: {e}", source.display()))?;
        }
    }
    Ok(())
}

/// A sample's `Cargo.toml`, which takes its version, edition, lints and dependencies from the
/// engine's workspace, as one that stands alone: each inherited value written out from
/// `workspace` (the engine's own `Cargo.toml`), path dependencies under `engine`, the
/// engine's licence and lints left behind, and an empty `[workspace]` so cargo looks no
/// further up.
fn standalone_cargo(cargo: &str, workspace: &str, engine: &str) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Value};

    let mut document: DocumentMut = cargo
        .parse()
        .map_err(|e| format!("the sample's `Cargo.toml`: {e}"))?;
    let workspace: DocumentMut = workspace
        .parse()
        .map_err(|e| format!("the engine's `Cargo.toml`: {e}"))?;
    let inherits = |item: &Item| {
        item.as_table_like()
            .and_then(|table| table.get("workspace"))
            .and_then(Item::as_bool)
            == Some(true)
    };

    if let Some(package) = document.get_mut("package").and_then(Item::as_table_mut) {
        // The engine's licence is the engine's; the copy is the developer's own project.
        package.remove("license");
        let keys: Vec<String> = package
            .iter()
            .filter(|(_, item)| inherits(item))
            .map(|(key, _)| key.to_owned())
            .collect();
        for key in keys {
            let value = workspace
                .get("workspace")
                .and_then(|workspace| workspace.get("package"))
                .and_then(|package| package.get(&key))
                .and_then(Item::as_value)
                .cloned()
                .ok_or_else(|| format!("the engine's workspace has no `package.{key}`"))?;
            package.insert(&key, Item::Value(value.decorated(" ", "")));
        }
    }
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let Some(dependencies) = document.get_mut(section).and_then(Item::as_table_mut) else {
            continue;
        };
        let keys: Vec<String> = dependencies
            .iter()
            .filter(|(_, item)| inherits(item))
            .map(|(key, _)| key.to_owned())
            .collect();
        for key in keys {
            let mut value = workspace
                .get("workspace")
                .and_then(|workspace| workspace.get("dependencies"))
                .and_then(|dependencies| dependencies.get(&key))
                .and_then(Item::as_value)
                .cloned()
                .ok_or_else(|| format!("the engine's workspace has no dependency `{key}`"))?;
            // A path in the workspace is relative to the engine.
            if let Value::InlineTable(table) = &mut value
                && let Some(path) = table.get("path").and_then(Value::as_str)
            {
                let absolute = format!("{engine}/{path}");
                table.insert("path", Value::from(absolute));
            }
            dependencies.insert(&key, Item::Value(value.decorated(" ", "")));
        }
    }
    document.remove("lints");
    if document.get("workspace").is_none() {
        document.insert("workspace", Item::Table(toml_edit::Table::new()));
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    const WORKSPACE: &str = "[workspace]\nmembers = []\n\n[workspace.package]\n\
                             version = \"0.1.0\"\nedition = \"2024\"\nrust-version = \"1.97.1\"\n\
                             license = \"MIT OR Apache-2.0\"\n\n[workspace.dependencies]\n\
                             ackee = { path = \"sdk/rust/ackee\" }\nserde = { version = \"1.0\", features = [\"derive\"] }\n";

    #[test]
    fn a_samples_cargo_file_stands_alone() {
        let sample = "[package]\nname = \"blaster_rust\"\nversion.workspace = true\n\
                      edition.workspace = true\nrust-version.workspace = true\n\
                      license.workspace = true\npublish = false\n\n[lib]\n\
                      crate-type = [\"cdylib\", \"rlib\"]\n\n[dependencies]\n\
                      ackee.workspace = true\nserde.workspace = true\n\n[lints]\nworkspace = true\n";
        let alone = standalone_cargo(sample, WORKSPACE, "D:/engine").unwrap();
        let parsed: toml::Table = toml::from_str(&alone).unwrap();
        let package = &parsed["package"];
        assert_eq!(package["version"].as_str(), Some("0.1.0"));
        assert_eq!(package["edition"].as_str(), Some("2024"));
        assert_eq!(package["rust-version"].as_str(), Some("1.97.1"));
        assert!(package.get("license").is_none(), "{alone}");
        assert_eq!(
            parsed["dependencies"]["ackee"]["path"].as_str(),
            Some("D:/engine/sdk/rust/ackee")
        );
        assert_eq!(
            parsed["dependencies"]["serde"]["version"].as_str(),
            Some("1.0")
        );
        assert!(parsed.get("lints").is_none(), "{alone}");
        assert!(parsed.get("workspace").is_some(), "{alone}");
        assert!(!alone.contains("workspace = true"), "{alone}");
        assert!(
            alone.contains("crate-type = [\"cdylib\", \"rlib\"]"),
            "{alone}"
        );

        let unknown = "[dependencies]\nmystery.workspace = true\n";
        assert!(
            standalone_cargo(unknown, WORKSPACE, "D:/engine")
                .unwrap_err()
                .contains("mystery")
        );
    }

    #[test]
    fn a_copy_keeps_the_samples_layout() {
        let root =
            std::env::temp_dir().join(format!("ackee_project_sample_copy_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let engine = root.join("engine");
        let samples = engine.join("samples");
        let write = |path: &str, text: &str| {
            let path = samples.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        std::fs::create_dir_all(&samples).unwrap();
        std::fs::write(engine.join("Cargo.toml"), WORKSPACE).unwrap();
        write(
            "blaster_rust/ackee.toml",
            "[project]\nname = \"blaster_rust\"\nlanguage = \"rust\"\n[game]\n\
             scene = \"../blaster_assets/level.ron\"\n",
        );
        write(
            "blaster_rust/Cargo.toml",
            "[package]\nname = \"blaster_rust\"\nversion.workspace = true\n\n[dependencies]\n\
             ackee.workspace = true\n\n[lints]\nworkspace = true\n",
        );
        write(
            "blaster_rust/src/lib.rs",
            "const HUD: &str = include_str!(\"../../blaster_assets/ui/hud.ui.ron\");\n",
        );
        write("blaster_rust/target/debug/big.bin", "not copied");
        write("blaster_rust/.ackee/editor.ron", "not copied");
        write(
            "blaster_assets/level.ron",
            "(prefab: \"../shared_assets/rock.ron\")",
        );
        write("blaster_assets/ui/hud.ui.ron", "()");
        write("blaster_assets/textures/ship.png", "png");
        write("shared_assets/rock.ron", "()");
        write("unrelated_assets/thing.ron", "()");
        write(
            "blaster_cpp/ackee.toml",
            "[project]\nname = \"blaster_cpp\"\nlanguage = \"cpp\"\n",
        );
        write(
            "blaster_cpp/CMakeLists.txt",
            "find_package(ackee CONFIG REQUIRED PATHS \"${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp\" NO_DEFAULT_PATH)\n\
             ackee_embed_text(blaster_cpp FILE ../blaster_assets/ui/hud.ui.ron NAME hud_layout)\n",
        );

        let games = root.join("games");
        let copied = copy(&engine, "blaster", Language::Rust, &games, "my_blaster").unwrap();
        assert_eq!(
            copied.folders,
            ["blaster_rust", "blaster_assets", "shared_assets"],
            "the project, what it names, and what that names"
        );
        assert_eq!(copied.project, copied.dir.join("blaster_rust"));
        let made = |path: &str| copied.dir.join(path);
        assert!(made("blaster_rust/src/lib.rs").is_file());
        assert!(made("blaster_assets/textures/ship.png").is_file());
        assert!(made("shared_assets/rock.ron").is_file());
        assert!(!made("unrelated_assets").exists());
        assert!(!made("blaster_cpp").exists());
        assert!(
            !made("blaster_rust/target").exists(),
            "builds are not copied"
        );
        assert!(!made("blaster_rust/.ackee").exists());
        assert!(made("blaster_rust/.gitignore").is_file());
        // The paths between them are the sample's own, untouched.
        assert!(
            std::fs::read_to_string(made("blaster_rust/ackee.toml"))
                .unwrap()
                .contains("../blaster_assets/level.ron")
        );
        let cargo = std::fs::read_to_string(made("blaster_rust/Cargo.toml")).unwrap();
        let engine_text = engine.to_string_lossy().replace('\\', "/");
        assert!(
            cargo.contains(&format!("{engine_text}/sdk/rust/ackee")),
            "{cargo}"
        );
        assert!(!cargo.contains("workspace = true"), "{cargo}");

        let cpp = copy(&engine, "blaster", Language::Cpp, &games, "my_blaster_cpp").unwrap();
        assert_eq!(
            cpp.folders,
            ["blaster_cpp", "blaster_assets", "shared_assets"]
        );
        let cmake = std::fs::read_to_string(cpp.project.join("CMakeLists.txt")).unwrap();
        assert!(
            cmake.contains(&format!("\"{engine_text}/sdk/cpp\"")),
            "{cmake}"
        );
        assert!(cmake.contains("../blaster_assets/ui/hud.ui.ron"), "{cmake}");

        // What is refused.
        assert!(
            copy(&engine, "blaster", Language::Rust, &games, "my_blaster")
                .unwrap_err()
                .contains("already exists")
        );
        assert!(
            copy(&engine, "blaster", Language::Graph, &games, "g")
                .unwrap_err()
                .contains("no sample `blaster` in Graph")
        );
        assert!(copy(&engine, "nothing", Language::Rust, &games, "n").is_err());
        assert!(
            copy(&engine, "blaster", Language::Rust, &games, "a/b")
                .unwrap_err()
                .contains("not a folder name")
        );
        let _ = std::fs::remove_dir_all(root);
    }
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

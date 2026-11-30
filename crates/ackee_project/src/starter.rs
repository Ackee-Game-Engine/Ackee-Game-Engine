//! The starter templates (Phase 91a): a first-person shooter, a third-person action game, a
//! top-down game and a co-op survival game, each in C++, Rust and graphs.
//!
//! A template is not a copy of anything kept apart from the engine: it *is* a sample. The
//! shooter's Rust version is `samples/starter_fps_rust`, its C++ one `samples/starter_fps_cpp`,
//! its graphs `samples/starter_fps_graph`, and the four share `samples/starter_assets` (the
//! starter pack and each template's level). `samples/parity.toml` plays every one of them on
//! every CI run and requires the three languages to report the same numbers, so what
//! `ackee new --template` hands a new user is code that is known to build, run and agree.
//!
//! Making a project from one copies the sample's sources with its name replaced by the
//! project's, writes the build files a project outside the engine's tree needs (a standalone
//! `Cargo.toml`, a `CMakeLists.txt` that finds the SDK where the engine is), and copies the
//! starter pack and the template's own level into the project's `assets/`. The other
//! templates' levels are left out.

use std::path::{Path, PathBuf};

use crate::{Language, is_identifier, new_dlss_project_id, normalize};

/// One of the starter templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Template {
    /// A first-person shooter: a firing range with targets, a rifle, a round clock.
    Fps,
    /// A third-person action game: a courtyard, a sword, enemies that chase, gems.
    ThirdPerson,
    /// A top-down game: an arena, waves of enemies, a blaster, coins.
    TopDown,
    /// A co-op survival game: a campfire to keep burning through the night, for one or two.
    Survival,
}

impl Template {
    pub const ALL: [Self; 4] = [Self::Fps, Self::ThirdPerson, Self::TopDown, Self::Survival];

    /// What `--template` takes, and the prefix of the template's files in the starter assets.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fps => "fps",
            Self::ThirdPerson => "third_person",
            Self::TopDown => "top_down",
            Self::Survival => "survival",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Fps => "First-person shooter",
            Self::ThirdPerson => "Third-person action",
            Self::TopDown => "Top-down arena",
            Self::Survival => "Co-op survival",
        }
    }

    /// A sentence on what the template's game is.
    pub fn description(self) -> &'static str {
        match self {
            Self::Fps => {
                "A firing range: walk, jump, look with the mouse and shoot targets that sway and \
                 fall, with a magazine to reload and a round clock."
            }
            Self::ThirdPerson => {
                "A courtyard seen over the shoulder: run, dodge and swing a sword at enemies that \
                 chase you, and collect the gems."
            }
            Self::TopDown => {
                "An arena seen from above: move with one hand, aim and fire with the other, and \
                 survive waves of enemies that pour in from the gates."
            }
            Self::Survival => {
                "A campfire in a clearing for one or two players: gather wood, keep the fire \
                 burning, and drive off what comes out of the dark at night."
            }
        }
    }

    /// The book page that builds on it, relative to the book's `src`.
    pub fn book_page(self) -> &'static str {
        match self {
            Self::Fps => "first-game/fps.md",
            Self::ThirdPerson => "first-game/third-person.md",
            Self::TopDown => "first-game/top-down.md",
            Self::Survival => "first-game/survival.md",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.replace('-', "_");
        Self::ALL
            .into_iter()
            .find(|t| t.name() == text)
            .or(match text.as_str() {
                "shooter" | "first_person" => Some(Self::Fps),
                "action" | "thirdperson" => Some(Self::ThirdPerson),
                "topdown" | "arena" => Some(Self::TopDown),
                "coop" | "co_op" => Some(Self::Survival),
                _ => None,
            })
    }

    /// The sample a language's version of the template is (`starter_fps_rust`).
    pub fn sample(self, language: Language) -> String {
        format!("starter_{}_{}", self.name(), language_suffix(language))
    }

    /// The sample directory of a language's version under the engine's `samples`.
    pub fn sample_dir(self, engine_root: &Path, language: Language) -> PathBuf {
        engine_root.join("samples").join(self.sample(language))
    }

    /// The level the template's game opens, relative to the assets.
    pub fn scene(self) -> String {
        format!("{}.level.ron", self.name())
    }

    /// The replay the template's tests play, relative to the assets.
    pub fn replay(self) -> String {
        format!("{}/replays/play.ron", self.name())
    }
}

/// The shared assets every template copies from, under the engine's `samples`.
pub const ASSETS: &str = "starter_assets";

fn language_suffix(language: Language) -> &'static str {
    match language {
        Language::Rust => "rust",
        Language::Cpp => "cpp",
        Language::Graph => "graph",
    }
}

/// The `Cargo.toml` of a Rust project outside the engine's workspace; `{name}` and `{engine}`
/// are filled in. `ackee new`'s plain Rust template writes the same one.
pub const RUST_CARGO: &str = r#"[package]
name = "{name}"
version = "0.1.0"
# Ackee gameplay modules require Rust edition 2024 or newer.
edition = "2024"
rust-version = "1.97.1"
publish = false

[lib]
# rlib too, so `ackee package --static` can link the module into a player.
crate-type = ["cdylib", "rlib"]

[dependencies]
ackee = { path = "{engine}/sdk/rust/ackee" }

# A standalone workspace, so the project builds on its own.
[workspace]
"#;

/// What an assistant reads to find the project's MCP server. Claude Code picks this up from the
/// project directory on its own; Claude Desktop and Cursor take the same `mcpServers` entry in
/// their own configuration, with the project's path in place of `.`.
pub const MCP_CONFIG: &str = r#"{
  "mcpServers": {
    "ackee": {
      "command": "ackee",
      "args": ["mcp", "."]
    }
  }
}
"#;

/// The `.gitignore` of a new project in `language`.
pub fn gitignore(language: Language) -> &'static str {
    match language {
        Language::Rust => "/target/\n/build-static/\n/dist/\n/.ackee/\n",
        Language::Cpp => "/build/\n/build-release/\n/build-static/\n/dist/\n/.ackee/\n",
        Language::Graph => "/dist/\n/.ackee/\n",
    }
}

/// Directories of a sample that are builds or per-user state, never copied.
const SKIPPED_DIRS: &[&str] = &[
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

/// Files a project gets written fresh rather than copied.
const WRITTEN_FILES: &[&str] = &["ackee.toml", "Cargo.toml", "CMakeLists.txt", ".gitignore"];

/// Lines of a sample's `ackee.toml` that start with this are notes about the sample in the
/// engine's tree, and are left out of a new project. So is a table or a setting with such a
/// note after it, which is the sample's own: its `[cook]` keeps textures uncompressed so that
/// its packaged frame is its loose one (`ackee parity`), and a new project cooks with the
/// defaults.
const SAMPLE_NOTE: &str = "#:";

/// Whether a line of a sample's `ackee.toml` stays with the sample: its comment, if it has
/// one, is a [`SAMPLE_NOTE`]. A `#` inside a quoted value starts no comment.
fn is_the_samples(line: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    for (at, character) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' => return line[at..].starts_with(SAMPLE_NOTE),
            None => {}
        }
    }
    false
}

/// Files whose text has the sample's name replaced; the rest are copied byte for byte.
fn is_text(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("rs" | "cpp" | "hpp" | "h" | "cppm" | "ron" | "toml" | "txt" | "md" | "json" | "py")
    )
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub dir: PathBuf,
    /// Every file written, relative to `dir`, with forward slashes, sorted.
    pub files: Vec<String>,
}

/// Makes `<parent>/<name>` from `template` in `language`, from the samples of the engine at
/// `engine_root`.
pub fn create(
    parent: &Path,
    name: &str,
    language: Language,
    template: Template,
    engine_root: &Path,
) -> Result<Created, String> {
    if !is_identifier(name) {
        return Err(format!(
            "project name `{name}` may only use letters, digits and `_` (it becomes the module name)"
        ));
    }
    let source = template.sample_dir(engine_root, language);
    let assets = engine_root.join("samples").join(ASSETS);
    if !source.join("ackee.toml").is_file() || !assets.is_dir() {
        return Err(format!(
            "the engine at `{}` has no `{}` template ({} is missing)",
            engine_root.display(),
            template.name(),
            source.display()
        ));
    }
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    let dir = normalize(parent).map_err(|e| e.to_string())?.join(name);
    if dir.exists() {
        return Err(format!("`{}` already exists", dir.display()));
    }
    let sample = template.sample(language);
    let engine = engine_root.to_string_lossy().replace('\\', "/");
    let mut files = Vec::new();

    // The sources, renamed.
    copy_tree(
        &source,
        &dir,
        "",
        &mut files,
        &|relative| {
            let top = relative.split('/').next().unwrap_or_default();
            !SKIPPED_DIRS.contains(&top) && !WRITTEN_FILES.contains(&relative) && top != "tools"
        },
        &|text| text.replace(&sample, name),
    )?;

    // The build and project files, written for a project outside the engine's tree.
    let manifest = std::fs::read_to_string(source.join("ackee.toml")).map_err(|e| e.to_string())?;
    write(
        &dir,
        "ackee.toml",
        &manifest_for(&manifest, &sample, name, template),
        &mut files,
    )?;
    match language {
        Language::Rust => {
            let cargo = RUST_CARGO
                .replace("{name}", name)
                .replace("{engine}", &engine);
            write(&dir, "Cargo.toml", &cargo, &mut files)?;
        }
        Language::Cpp => {
            let cmake = std::fs::read_to_string(source.join("CMakeLists.txt"))
                .map_err(|e| e.to_string())?
                .replace(
                    "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp",
                    &format!("{engine}/sdk/cpp"),
                )
                .replace(&sample, name);
            write(&dir, "CMakeLists.txt", &cmake, &mut files)?;
        }
        Language::Graph => {}
    }
    write(&dir, ".gitignore", gitignore(language), &mut files)?;
    write(&dir, ".mcp.json", MCP_CONFIG, &mut files)?;

    // The starter pack and this template's own level, not the others'.
    let others: Vec<&str> = Template::ALL
        .into_iter()
        .filter(|t| *t != template)
        .map(Template::name)
        .collect();
    copy_tree(
        &assets,
        &dir.join("assets"),
        "assets/",
        &mut files,
        &|relative| {
            let top = relative.split('/').next().unwrap_or_default();
            let owner = top.split('.').next().unwrap_or_default();
            !others.contains(&owner) && top != "tools"
        },
        &|text| text.to_owned(),
    )?;
    files.sort();
    Ok(Created { dir, files })
}

/// A sample's `ackee.toml` as a new project's: the name, the assets where the project keeps
/// them, the window titled after the project, a DLSS project id of its own, and neither the
/// notes about the sample nor the settings that are the sample's own.
fn manifest_for(manifest: &str, sample: &str, name: &str, template: Template) -> String {
    let mut out = format!(
        "# Made by `ackee new --template {}`: {}.\n# The book's \"Your first game\" chapter \
         ({}) walks through changing it.\n",
        template.name(),
        template.title().to_lowercase(),
        template.book_page()
    );
    for line in manifest.lines() {
        if is_the_samples(line) {
            continue;
        }
        if line.starts_with("title = ") {
            out.push_str(&format!("title = \"{name}\"\n"));
            continue;
        }
        out.push_str(
            &line
                .replace(sample, name)
                .replace("../starter_assets/", "assets/"),
        );
        out.push('\n');
        if line.starts_with("language = ") {
            out.push_str(
                "# This game's id for NVIDIA's driver when it upscales with DLSS; keep it for the\n\
                 # game's life, and don't copy it into another project.\n",
            );
            out.push_str(&format!(
                "dlss_project_id = \"{}\"\n",
                new_dlss_project_id()
            ));
            out.push_str(&crate::launcher_lines(name, template.description()));
        }
    }
    // The sample's own lines are its last, and leave no blank ones behind them.
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

fn write(dir: &Path, relative: &str, text: &str, files: &mut Vec<String>) -> Result<(), String> {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    files.push(relative.to_owned());
    Ok(())
}

/// Copies the files under `from` that `keep` (given each path relative to `from`) keeps into
/// `to`, text through `edit`, recording each as `prefix` + its relative path.
fn copy_tree(
    from: &Path,
    to: &Path,
    prefix: &str,
    files: &mut Vec<String>,
    keep: &dyn Fn(&str) -> bool,
    edit: &dyn Fn(&str) -> String,
) -> Result<(), String> {
    let mut stack = vec![PathBuf::new()];
    while let Some(relative) = stack.pop() {
        let dir = from.join(&relative);
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let child = relative.join(entry.file_name());
            let key = child.to_string_lossy().replace('\\', "/");
            if !keep(&key) {
                continue;
            }
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                stack.push(child);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let target = to.join(&child);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let source = entry.path();
            if is_text(&source) {
                let text = std::fs::read_to_string(&source)
                    .map_err(|e| format!("cannot read `{}`: {e}", source.display()))?;
                std::fs::write(&target, edit(&text))
            } else {
                std::fs::copy(&source, &target).map(|_| ())
            }
            .map_err(|e| format!("cannot write `{}`: {e}", target.display()))?;
            files.push(format!("{prefix}{key}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_parse_by_name_and_by_their_other_names() {
        for template in Template::ALL {
            assert_eq!(Template::parse(template.name()), Some(template));
        }
        assert_eq!(Template::parse("third-person"), Some(Template::ThirdPerson));
        assert_eq!(Template::parse("shooter"), Some(Template::Fps));
        assert_eq!(Template::parse("co-op"), Some(Template::Survival));
        assert_eq!(Template::parse("racing"), None);
        assert_eq!(Template::Fps.sample(Language::Graph), "starter_fps_graph");
        assert_eq!(Template::TopDown.scene(), "top_down.level.ron");
    }

    #[test]
    fn a_samples_manifest_becomes_the_projects() {
        let sample = "[project]\nname = \"starter_fps_rust\"\nlanguage = \"rust\"\n\
                      #: The template in the engine's tree.\n\n[game]\n\
                      scene = \"../starter_assets/fps.level.ron\"\n\n[window]\n\
                      title = \"Starter Shooter (Rust)\"\n";
        let made = manifest_for(sample, "starter_fps_rust", "my_game", Template::Fps);
        let manifest = crate::Manifest::parse(&made).unwrap();
        assert_eq!(manifest.project.name, "my_game");
        assert!(manifest.project.dlss_project_id.is_some());
        assert_eq!(manifest.game.unwrap().scene, "assets/fps.level.ron");
        assert_eq!(manifest.window.title.as_deref(), Some("my_game"));
        assert_eq!(manifest.project.title.as_deref(), Some("my_game"));
        assert_eq!(
            manifest.project.description.as_deref(),
            Some(Template::Fps.description())
        );
        assert_eq!(
            manifest.project.engine.as_deref(),
            Some(crate::ENGINE_VERSION)
        );
        assert!(!made.contains("engine's tree"), "{made}");
        assert!(
            made.starts_with("# Made by `ackee new --template fps`"),
            "{made}"
        );
    }

    #[test]
    fn a_samples_own_settings_stay_with_the_sample() {
        let sample = "[project]\nname = \"starter_fps_rust\"\nlanguage = \"rust\"\n\n[game]\n\
                      scene = \"../starter_assets/fps.level.ron\"\n\n[window]\n\
                      title = \"Starter Shooter (Rust)\"\n\n\
                      #: Uncompressed, for the parity table.\n\
                      [cook]                    #: the sample's\n\
                      compress_textures = false #: the sample's\n";
        assert!(
            !crate::Manifest::parse(sample)
                .unwrap()
                .cook
                .compress_textures
        );
        let made = manifest_for(sample, "starter_fps_rust", "my_game", Template::Fps);
        let manifest = crate::Manifest::parse(&made).unwrap();
        assert_eq!(manifest.cook, crate::CookSection::default(), "{made}");
        assert!(
            !made.contains("[cook]") && !made.contains(SAMPLE_NOTE),
            "{made}"
        );
        assert!(made.ends_with("title = \"my_game\"\n"), "{made:?}");

        // Only a comment is a note: a value may hold the two characters, and a setting with an
        // ordinary comment is the project's too.
        for kept in [
            "icon = \"art/#:1.png\"",
            "icon = 'art/#:1.png'",
            "icon = \"a \\\" #: b\"",
            "vsync = true # not #: a note",
            "[cook]",
        ] {
            assert!(!is_the_samples(kept), "{kept}");
        }
        for left in [
            "#: a note",
            "  #: an indented note",
            "[cook] #: the sample's",
            "icon = \"art/#1.png\" #: the sample's",
        ] {
            assert!(is_the_samples(left), "{left}");
        }
    }

    #[test]
    fn every_template_is_in_the_engines_samples_in_every_language() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        for template in Template::ALL {
            for language in [Language::Rust, Language::Cpp, Language::Graph] {
                let dir = template.sample_dir(&root, language);
                let text = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
                let manifest = crate::Manifest::parse(&text).unwrap();
                let sample = template.sample(language);
                assert_eq!(manifest.project.name, sample);
                assert_eq!(manifest.project.language, language);
                let game = manifest.game.expect("a template opens a level");
                assert_eq!(game.scene, format!("../{ASSETS}/{}", template.scene()));
                // The starter pack's materials are textured and block compression is lossy, so
                // the sample, whose packaged frame `ackee parity` holds to its loose one byte
                // for byte, keeps them uncompressed; the project made from it cooks as every
                // new project does.
                assert!(
                    !manifest.cook.compress_textures,
                    "{sample}: a packaged template draws its loose frame only with `[cook] \
                     compress_textures = false`"
                );
                let made = manifest_for(&text, &sample, "my_game", template);
                assert_eq!(
                    crate::Manifest::parse(&made).unwrap().cook,
                    crate::CookSection::default(),
                    "{sample}: {made}"
                );
            }
            let assets = root.join("samples").join(ASSETS);
            assert!(assets.join(template.scene()).is_file());
            assert!(assets.join(template.replay()).is_file());
        }
    }
}

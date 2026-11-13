//! What this engine says about itself when asked in JSON (Phase 93b): `ackee --version --json`,
//! `ackee new --templates --json` and `ackee samples [--json]`.
//!
//! The Ackee Launcher links no engine; it runs each engine's `ackee` and reads these. The
//! answers are `ackee_launcher_core::probe`'s types, serialized, so what is printed here is
//! what the launcher reads.

use std::path::Path;

use ackee_launcher_core::probe::{
    Abi, EngineInfo, GraphicsChoices, GraphicsPresetInfo, GraphicsSwitchInfo, Programs, SampleInfo,
    SampleLanguage, SampleList, TemplateInfo, TemplateList,
};
use ackee_launcher_core::stored_path;
use ackee_project::Language;
use ackee_project::starter::Template;

use crate::paths;

pub const SAMPLES_USAGE: &str = "\
ackee samples [--json]
    The samples this engine comes with: each one's name, title and the languages it is in.
    `ackee run samples/<name>_<language>` plays one.
ackee samples copy <name> [--lang cpp|rust|graph] [--dir <parent-dir>] [--as <folder>]
    Copy a sample out of the engine as a project of your own, in <parent-dir>/<folder>
    (default: the current folder, and the sample's name). The project and the sample
    folders it reaches for (its assets) are copied side by side, so no path between them
    changes; only how the project finds the engine is rewritten. --lang defaults to the
    first language the sample is in.";

fn pretty<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).expect("an answer serializes")
}

/// What `--lang` takes for a language.
fn language_name(language: Language) -> &'static str {
    match language {
        Language::Cpp => "cpp",
        Language::Rust => "rust",
        Language::Graph => "graph",
    }
}

/// What this engine is.
pub fn engine_info() -> EngineInfo {
    let program = |name: &str| {
        paths::sibling_executable(name)
            .ok()
            .map(|path| stored_path(&path))
    };
    EngineInfo {
        version: ackee_project::ENGINE_VERSION.to_owned(),
        abi: Abi {
            major: ackee_engine::script_host::ffi::ACKEE_API_VERSION_MAJOR,
            minor: ackee_engine::script_host::ffi::ACKEE_API_VERSION_MINOR,
        },
        commit: option_env!("ACKEE_BUILD_COMMIT").map(str::to_owned),
        profile: env!("ACKEE_BUILD_PROFILE").to_owned(),
        rustc: env!("ACKEE_BUILD_RUSTC").to_owned(),
        rust_version: env!("CARGO_PKG_RUST_VERSION").to_owned(),
        engine_root: paths::engine_root().ok().map(|root| stored_path(&root)),
        programs: Programs {
            ackee: std::env::current_exe().ok().map(|path| stored_path(&path)),
            player: program("ackee_player"),
            editor: program("ackee_editor"),
            launcher: program("ackee_launcher"),
        },
        older: false,
    }
}

/// `ackee --version --json`.
pub fn print_engine_info() {
    println!("{}", pretty(&engine_info()));
}

/// Everything `ackee new` can make: the blank project, then the starter templates.
pub fn templates() -> TemplateList {
    let languages: Vec<String> = [Language::Cpp, Language::Rust, Language::Graph]
        .map(language_name)
        .map(str::to_owned)
        .to_vec();
    let engine = paths::engine_root().ok();
    let mut templates = vec![TemplateInfo {
        name: String::new(),
        title: "Blank project".to_owned(),
        description: "One Rotator component on a spinning cube: the smallest project that \
                      runs, to build your own game on."
            .to_owned(),
        languages: languages.clone(),
        book_page: Some("first-component.md".to_owned()),
        preview: None,
    }];
    templates.extend(Template::ALL.map(|template| {
        TemplateInfo {
            name: template.name().to_owned(),
            title: template.title().to_owned(),
            description: template.description().to_owned(),
            languages: languages.clone(),
            book_page: Some(template.book_page().to_owned()),
            preview: engine
                .as_deref()
                .and_then(|root| template_preview(root, template)),
        }
    }));
    TemplateList {
        templates,
        graphics: Some(graphics_choices()),
    }
}

/// The graphics switches a project's `[graphics]` holds, and the presets of them.
fn graphics_choices() -> GraphicsChoices {
    use ackee_project::graphics::{PRESETS, SWITCHES};
    GraphicsChoices {
        switches: SWITCHES
            .iter()
            .map(|switch| GraphicsSwitchInfo {
                name: switch.name.to_owned(),
                title: switch.title.to_owned(),
                description: switch.description.to_owned(),
                choices: switch.choices.iter().map(|c| (*c).to_owned()).collect(),
            })
            .collect(),
        presets: PRESETS
            .iter()
            .map(|preset| GraphicsPresetInfo {
                name: preset.name.to_owned(),
                title: preset.title.to_owned(),
                description: preset.description.to_owned(),
                values: preset.values.iter().map(|value| *value as u32).collect(),
            })
            .collect(),
    }
}

/// A template's picture, where the engine has one: `samples/starter_assets/previews/<name>.png`.
fn template_preview(engine_root: &Path, template: Template) -> Option<String> {
    let path = engine_root
        .join("samples/starter_assets/previews")
        .join(format!("{}.png", template.name()));
    path.is_file().then(|| stored_path(&path))
}

/// `ackee new --templates --json`.
pub fn print_templates_json() {
    println!("{}", pretty(&templates()));
}

/// The samples of the engine at `engine_root`.
pub fn samples(engine_root: &Path) -> SampleList {
    SampleList {
        samples: ackee_project::samples::list(engine_root)
            .into_iter()
            .map(|sample| SampleInfo {
                name: sample.name,
                title: sample.title,
                description: sample.description,
                languages: sample
                    .languages
                    .iter()
                    .map(|(language, dir)| SampleLanguage {
                        language: language_name(*language).to_owned(),
                        dir: stored_path(dir),
                    })
                    .collect(),
                picture: sample.picture.as_deref().map(stored_path),
            })
            .collect(),
    }
}

/// `ackee samples [--json]`.
pub fn cmd_samples(args: &[String]) -> Result<(), String> {
    let parsed = crate::parse(args, &["--json"], &["--lang", "--dir", "--as"])?;
    match parsed.positional.as_slice() {
        [] => {}
        [action, name] if action == "copy" => return copy_sample(&parsed, name),
        _ => return Err(format!("unexpected arguments\n\n{SAMPLES_USAGE}")),
    }
    let list = samples(&paths::engine_root()?);
    if parsed.has("--json") {
        println!("{}", pretty(&list));
        return Ok(());
    }
    for sample in &list.samples {
        let languages: Vec<&str> = sample
            .languages
            .iter()
            .map(|language| language.language.as_str())
            .collect();
        println!(
            "{:<22}{}  ({})",
            sample.name,
            sample.title,
            languages.join(", ")
        );
        if !sample.description.is_empty() {
            println!("{:<22}{}", "", sample.description);
        }
    }
    println!(
        "\n{} samples. Play one with `ackee run samples/<name>_<language>`.",
        list.samples.len()
    );
    Ok(())
}

/// `ackee samples copy <name> ...`.
fn copy_sample(parsed: &crate::Parsed, name: &str) -> Result<(), String> {
    let engine = paths::engine_root()?;
    let sample = ackee_project::samples::list(&engine)
        .into_iter()
        .find(|sample| sample.name == name)
        .ok_or_else(|| format!("no sample `{name}` (`ackee samples` lists them)"))?;
    let language = match parsed.value("--lang") {
        None => sample.languages[0].0,
        Some("cpp" | "c++") => Language::Cpp,
        Some("rust" | "rs") => Language::Rust,
        Some("graph") => Language::Graph,
        Some(other) => {
            return Err(format!(
                "unknown language `{other}` (expected `cpp`, `rust` or `graph`)"
            ));
        }
    };
    let parent = Path::new(parsed.value("--dir").unwrap_or("."));
    let folder = parsed.value("--as").unwrap_or(name);
    let copied = ackee_project::samples::copy(&engine, name, language, parent, folder)?;
    println!(
        "copied {} ({}) to {}",
        sample.title,
        language.display_name(),
        copied.dir.display()
    );
    for folder in &copied.folders {
        println!("    {folder}");
    }
    crate::registry::record(&copied.project);
    println!("next:  ackee run {}", copied.project.display());
    Ok(())
}

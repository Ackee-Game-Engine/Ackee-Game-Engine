//! Debugger launch configurations (Phase 47f): what `ackee new` and `ackee edit` write so a
//! project's native code can be stepped through in VS Code or Visual Studio.
//!
//! Two configurations each: **Edit** starts the editor on the project with its module (press
//! Play and the module's components run under the debugger), and **Play** starts the player on
//! the project's scene. Both load the debug build of the module that `ackee build` makes, so
//! its symbols are beside it, and VS Code runs `ackee build` first. The editor and player are
//! the ones beside the `ackee` that wrote the files.
//!
//! The debugger differs by platform -- Visual Studio's on Windows, LLDB (CodeLLDB) for Rust and
//! GDB for C++ elsewhere -- so the files are written for the platform `ackee` runs on.

use std::path::{Path, PathBuf};

use ackee_project::{Language, Project};
use serde_json::{Value, json};

/// The platform the files are written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    Linux,
    MacOs,
}

impl TargetOs {
    pub fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    fn exe(self, name: &str) -> String {
        match self {
            Self::Windows => format!("{name}.exe"),
            Self::Linux | Self::MacOs => name.to_owned(),
        }
    }
}

/// What the configurations need of a project.
#[derive(Debug, Clone)]
pub struct LaunchTarget<'a> {
    pub name: &'a str,
    pub language: Language,
    /// The startup scene and input map, relative to the project.
    pub scene: Option<&'a str>,
    pub input: Option<&'a str>,
    /// Graph modules, `(name, dir relative to the project)`.
    pub graphs: Vec<(String, String)>,
    /// Where Cargo builds a Rust project, as Cargo reports it: relative to the project when
    /// inside it, absolute otherwise (`CARGO_TARGET_DIR`, or a workspace above the project).
    /// `None` is Cargo's default, `target` in the project.
    pub cargo_target_dir: Option<String>,
    /// The library's name when it differs from the project's (Cargo's `[lib] name`, or a
    /// package name with dashes).
    pub lib_name: Option<String>,
}

/// Whether a forward-slashed path is absolute on either platform (`/x`, `C:/x`, `//server`).
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/') || (bytes.len() > 2 && bytes[1] == b':' && bytes[2] == b'/')
}

/// The debug module `ackee build` makes: relative to the workspace folder, or absolute when the
/// build lands outside it.
pub fn module_path(target: &LaunchTarget<'_>, os: TargetOs) -> Option<String> {
    let name = target.lib_name.as_deref().unwrap_or(target.name);
    let cargo = target
        .cargo_target_dir
        .as_deref()
        .unwrap_or("target")
        .trim_end_matches('/');
    match (target.language, os) {
        (Language::Rust, TargetOs::Windows) => Some(format!("{cargo}/debug/{name}.dll")),
        (Language::Rust, TargetOs::Linux) => Some(format!("{cargo}/debug/lib{name}.so")),
        (Language::Cpp, TargetOs::Windows) => Some(format!("build/bin/{name}.dll")),
        (Language::Rust, TargetOs::MacOs) => Some(format!("{cargo}/debug/lib{name}.dylib")),
        (Language::Cpp, TargetOs::Linux) => Some(format!("build/bin/{name}.so")),
        (Language::Cpp, TargetOs::MacOs) => Some(format!("build/bin/{name}.dylib")),
        (Language::Graph, _) => None,
    }
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The editor's and the player's arguments, with `folder` standing for the project directory.
fn arguments(target: &LaunchTarget<'_>, os: TargetOs, folder: &str) -> (Vec<String>, Vec<String>) {
    let module = module_path(target, os).map(|m| {
        if is_absolute(&m) {
            m
        } else {
            format!("{folder}/{m}")
        }
    });
    let mut editor = vec!["--project".to_owned(), folder.to_owned()];
    let mut player = vec![
        "--project".to_owned(),
        format!("{folder}/{}", ackee_project::MANIFEST_FILE),
    ];
    if let Some(module) = &module {
        editor.extend(["--module".to_owned(), module.clone()]);
        player.extend(["--module".to_owned(), module.clone()]);
    }
    if let Some(scene) = target.scene {
        player.extend(["--scene".to_owned(), format!("{folder}/{scene}")]);
    }
    if let Some(input) = target.input {
        player.extend(["--input".to_owned(), format!("{folder}/{input}")]);
    }
    for (name, dir) in &target.graphs {
        player.extend(["--graph".to_owned(), format!("{name}={folder}/{dir}")]);
    }
    (editor, player)
}

/// `.vscode/launch.json`.
pub fn vscode_launch(target: &LaunchTarget<'_>, os: TargetOs, bin_dir: &Path) -> String {
    let folder = "${workspaceFolder}";
    let (editor_args, player_args) = arguments(target, os, folder);
    let configuration = |name: &str, program: &str, args: Vec<String>| -> Value {
        let program = forward(&bin_dir.join(os.exe(program)));
        let mut config = json!({
            "name": name,
            "request": "launch",
            "program": program,
            "args": args,
            "cwd": folder,
        });
        let fields = config.as_object_mut().expect("an object");
        match (os, target.language) {
            (TargetOs::Windows, _) => {
                fields.insert("type".into(), json!("cppvsdbg"));
                fields.insert("console".into(), json!("integratedTerminal"));
            }
            (TargetOs::Linux, Language::Cpp) => {
                fields.insert("type".into(), json!("cppdbg"));
                fields.insert("MIMode".into(), json!("gdb"));
            }
            (TargetOs::MacOs, Language::Cpp) => {
                fields.insert("type".into(), json!("cppdbg"));
                fields.insert("MIMode".into(), json!("lldb"));
            }
            (TargetOs::Linux | TargetOs::MacOs, _) => {
                fields.insert("type".into(), json!("lldb"));
            }
        }
        if target.language != Language::Graph {
            fields.insert("preLaunchTask".into(), json!("ackee: build"));
        }
        config
    };
    let launch = json!({
        "version": "0.2.0",
        "configurations": [
            configuration(&format!("Edit {} (ackee_editor)", target.name), "ackee_editor", editor_args),
            configuration(&format!("Play {} (ackee_player)", target.name), "ackee_player", player_args),
        ],
    });
    serde_json::to_string_pretty(&launch).expect("JSON") + "\n"
}

/// `.vscode/tasks.json`: `ackee build`, which the launch configurations run first.
pub fn vscode_tasks(bin_dir: &Path, os: TargetOs) -> String {
    let tasks = json!({
        "version": "2.0.0",
        "tasks": [{
            "label": "ackee: build",
            "type": "process",
            "command": forward(&bin_dir.join(os.exe("ackee"))),
            "args": ["build", "${workspaceFolder}"],
            "group": "build",
            "problemMatcher": [],
        }],
    });
    serde_json::to_string_pretty(&tasks).expect("JSON") + "\n"
}

/// `.vs/launch.vs.json`: Visual Studio's "Open Folder" (and CMake) launch configurations.
pub fn visual_studio_launch(target: &LaunchTarget<'_>, os: TargetOs, bin_dir: &Path) -> String {
    let folder = "${workspaceRoot}";
    let (editor_args, player_args) = arguments(target, os, folder);
    let configuration = |name: String, program: &str, args: Vec<String>| {
        json!({
            "type": if os == TargetOs::Windows { "default" } else { "cppgdb" },
            "project": forward(&bin_dir.join(os.exe(program))),
            "projectTarget": "",
            "name": name,
            "args": args,
            "currentDir": folder,
        })
    };
    let launch = json!({
        "version": "0.2.1",
        "defaults": {},
        "configurations": [
            configuration(format!("Edit {} (ackee_editor)", target.name), "ackee_editor", editor_args),
            configuration(format!("Play {} (ackee_player)", target.name), "ackee_player", player_args),
        ],
    });
    serde_json::to_string_pretty(&launch).expect("JSON") + "\n"
}

/// The files, by path relative to the project.
pub fn files(
    target: &LaunchTarget<'_>,
    os: TargetOs,
    bin_dir: &Path,
) -> Vec<(&'static str, String)> {
    vec![
        (".vscode/launch.json", vscode_launch(target, os, bin_dir)),
        (".vscode/tasks.json", vscode_tasks(bin_dir, os)),
        (
            ".vs/launch.vs.json",
            visual_studio_launch(target, os, bin_dir),
        ),
    ]
}

/// Where Cargo puts a Rust project's build and what its library is called, asked of Cargo
/// itself so `CARGO_TARGET_DIR`, `build.target-dir` and workspaces are followed. `(None, None)`
/// when Cargo can't say, which falls back to `target` in the project.
fn cargo_layout(project: &Project) -> (Option<String>, Option<String>) {
    let Ok(layout) = crate::builder::rust_layout(project) else {
        return (None, None);
    };
    let dir = match ackee_project::normalize(&layout.target_directory) {
        Ok(dir) => dir,
        Err(_) => layout.target_directory.clone(),
    };
    let dir = match dir.strip_prefix(&project.dir) {
        Ok(relative) => forward(relative),
        Err(_) => forward(&dir),
    };
    let lib = layout
        .lib_name
        .filter(|lib| *lib != project.manifest.project.name);
    (Some(dir), lib)
}

/// Writes the launch configurations into a loaded project, leaving any file that is already
/// there alone (it may be the user's own). The files written.
pub fn write_missing(project: &Project, bin_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let game = project.manifest.game.as_ref();
    let graphs: Vec<(String, String)> = project
        .manifest
        .graphs
        .iter()
        .map(|g| (g.name.clone(), g.dir.clone()))
        .collect();
    let (cargo_target_dir, lib_name) = match project.manifest.project.language {
        Language::Rust => cargo_layout(project),
        _ => (None, None),
    };
    let target = LaunchTarget {
        name: &project.manifest.project.name,
        language: project.manifest.project.language,
        scene: game.map(|g| g.scene.as_str()),
        input: game.and_then(|g| g.input.as_deref()),
        graphs,
        cargo_target_dir,
        lib_name,
    };
    let mut written = Vec::new();
    for (relative, text) in files(&target, TargetOs::host(), bin_dir) {
        let path = project.dir.join(relative);
        if path.exists() {
            continue;
        }
        std::fs::create_dir_all(path.parent().expect("has a parent"))
            .map_err(|e| format!("cannot create `{}`: {e}", path.display()))?;
        std::fs::write(&path, text)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(language: Language) -> LaunchTarget<'static> {
        LaunchTarget {
            name: "crates_game",
            language,
            scene: Some("assets/level.ron"),
            input: Some("assets/input.ron"),
            graphs: Vec::new(),
            cargo_target_dir: None,
            lib_name: None,
        }
    }

    fn program(config: &Value) -> &str {
        config["program"].as_str().unwrap()
    }

    #[test]
    fn launch_files_parse_and_name_the_right_executables() {
        let bin = Path::new("/opt/ackee/bin");
        for (os, editor, player) in [
            (
                TargetOs::Windows,
                "/opt/ackee/bin/ackee_editor.exe",
                "/opt/ackee/bin/ackee_player.exe",
            ),
            (
                TargetOs::Linux,
                "/opt/ackee/bin/ackee_editor",
                "/opt/ackee/bin/ackee_player",
            ),
            (
                TargetOs::MacOs,
                "/opt/ackee/bin/ackee_editor",
                "/opt/ackee/bin/ackee_player",
            ),
        ] {
            for language in [Language::Rust, Language::Cpp] {
                let target = target(language);
                let launch: Value = serde_json::from_str(&vscode_launch(&target, os, bin)).unwrap();
                let configs = launch["configurations"].as_array().unwrap();
                assert_eq!(program(&configs[0]), editor, "{os:?} {language:?}");
                assert_eq!(program(&configs[1]), player);
                let module = format!("${{workspaceFolder}}/{}", module_path(&target, os).unwrap());
                for config in configs {
                    let args: Vec<&str> = config["args"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|a| a.as_str().unwrap())
                        .collect();
                    assert!(
                        args.windows(2).any(|w| w == ["--module", module.as_str()]),
                        "{args:?}"
                    );
                    assert_eq!(config["preLaunchTask"], "ackee: build");
                }
                let debugger = configs[0]["type"].as_str().unwrap();
                let expected = match (os, language) {
                    (TargetOs::Windows, _) => "cppvsdbg",
                    (TargetOs::Linux | TargetOs::MacOs, Language::Cpp) => "cppdbg",
                    _ => "lldb",
                };
                assert_eq!(debugger, expected);
                let player_args = configs[1]["args"].as_array().unwrap();
                assert!(player_args.contains(&json!("${workspaceFolder}/assets/level.ron")));

                let vs: Value =
                    serde_json::from_str(&visual_studio_launch(&target, os, bin)).unwrap();
                let vs_configs = vs["configurations"].as_array().unwrap();
                assert_eq!(vs_configs[0]["project"], editor);
                assert_eq!(vs_configs[1]["project"], player);
                let tasks: Value = serde_json::from_str(&vscode_tasks(bin, os)).unwrap();
                assert!(
                    tasks["tasks"][0]["command"]
                        .as_str()
                        .unwrap()
                        .contains("ackee")
                );
            }
        }
        // The module's file is the one each toolchain makes on each platform.
        let rust = target(Language::Rust);
        assert_eq!(
            module_path(&rust, TargetOs::Windows).unwrap(),
            "target/debug/crates_game.dll"
        );
        assert_eq!(
            module_path(&rust, TargetOs::MacOs).unwrap(),
            "target/debug/libcrates_game.dylib"
        );
        assert_eq!(
            module_path(&target(Language::Cpp), TargetOs::MacOs).unwrap(),
            "build/bin/crates_game.dylib"
        );
        assert_eq!(
            module_path(&rust, TargetOs::Linux).unwrap(),
            "target/debug/libcrates_game.so"
        );
        let cpp = target(Language::Cpp);
        assert_eq!(
            module_path(&cpp, TargetOs::Linux).unwrap(),
            "build/bin/crates_game.so"
        );
        // A build outside the project (`CARGO_TARGET_DIR`, a workspace) is named absolutely,
        // with the library's own name; one inside it stays relative to the folder.
        for (dir, os, expected) in [
            (
                "D:/builds/shared",
                TargetOs::Windows,
                "D:/builds/shared/debug/crates_lib.dll",
            ),
            (
                "/home/me/ws/target",
                TargetOs::Linux,
                "/home/me/ws/target/debug/libcrates_lib.so",
            ),
            (
                "out/cargo",
                TargetOs::Linux,
                "${workspaceFolder}/out/cargo/debug/libcrates_lib.so",
            ),
        ] {
            let elsewhere = LaunchTarget {
                cargo_target_dir: Some(dir.to_owned()),
                lib_name: Some("crates_lib".to_owned()),
                ..target(Language::Rust)
            };
            let launch: Value = serde_json::from_str(&vscode_launch(&elsewhere, os, bin)).unwrap();
            for config in launch["configurations"].as_array().unwrap() {
                let args = config["args"].as_array().unwrap();
                let module = args
                    .windows(2)
                    .find(|w| w[0] == "--module")
                    .map(|w| w[1].as_str().unwrap())
                    .unwrap();
                assert_eq!(module, expected);
            }
        }
        // A graph project has no module to build or step through.
        let graph = target(Language::Graph);
        let launch: Value =
            serde_json::from_str(&vscode_launch(&graph, TargetOs::Linux, bin)).unwrap();
        assert!(launch["configurations"][0].get("preLaunchTask").is_none());
    }
}

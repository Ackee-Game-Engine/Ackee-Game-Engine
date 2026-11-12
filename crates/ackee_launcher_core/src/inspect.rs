//! What a project is, read from the project itself.
//!
//! The reader here wants only `[project]` from `ackee.toml` and takes everything else as it
//! finds it. A project saved by a newer engine, with sections and values this engine's
//! `ackee_project::Manifest` would refuse, therefore still lists; opening it is the newer
//! engine's business.

use std::path::{Path, PathBuf};

use ackee_project::MANIFEST_FILE;

use crate::engines::is_engine_checkout;

/// Whether a project could be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectState {
    Ok,
    /// Its folder, or the `ackee.toml` in it, is not there. The list keeps the row: a drive
    /// may be unplugged, and only the developer removes a project.
    Missing,
    /// `ackee.toml` is there and could not be understood; the text says why.
    Unreadable(String),
}

impl ProjectState {
    /// The word the command line and its JSON use.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Missing => "missing",
            Self::Unreadable(_) => "unreadable",
        }
    }
}

/// Whether a project's game is flat or has depth, as a card's tag says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    TwoD,
    ThreeD,
}

impl Space {
    /// The word the manifest, the command line and its JSON use: `2d` or `3d`.
    pub fn name(self) -> &'static str {
        match self {
            Self::TwoD => "2d",
            Self::ThreeD => "3d",
        }
    }
}

/// A project as a list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    pub dir: PathBuf,
    pub state: ProjectState,
    /// `[project] name`: the module's name. The folder's name where it could not be read.
    pub name: String,
    /// What to call it: `[project] title`, or `[window] title`, or the name.
    pub title: String,
    /// `[project] description`; empty where there is none.
    pub description: String,
    /// `[project] language` as written (`cpp`, `rust`, `graph`), or empty. Kept as text so a
    /// language a newer engine adds is shown, not refused.
    pub language: String,
    /// `[project] engine`: the version of the engine that last saved it.
    pub engine_version: Option<String>,
    /// The engine checkout the project builds against, read from its `Cargo.toml` or
    /// `CMakeLists.txt`, or found above it when the project lives inside a checkout. A folder
    /// that is not there is still reported: that is how a moved engine is noticed.
    pub engine_root: Option<PathBuf>,
    /// Its picture: `thumbnail.png` beside `ackee.toml` where the project has one, and
    /// otherwise `.ackee/thumbnail.png`, which the editor saves.
    pub thumbnail: Option<PathBuf>,
    /// Whether it is a 2D or a 3D game: `[project] space` where the project says, and otherwise
    /// the camera its startup scene has. `None` where neither says.
    pub space: Option<Space>,
}

/// Reads the project in `dir`. This never fails: what went wrong is the project's state.
pub fn inspect(dir: &Path) -> ProjectInfo {
    let folder_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut info = ProjectInfo {
        dir: dir.to_path_buf(),
        state: ProjectState::Ok,
        title: folder_name.clone(),
        name: folder_name,
        description: String::new(),
        language: String::new(),
        engine_version: None,
        engine_root: None,
        thumbnail: None,
        space: None,
    };
    let manifest_path = dir.join(MANIFEST_FILE);
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            info.state = ProjectState::Missing;
            return info;
        }
        Err(e) => {
            info.state =
                ProjectState::Unreadable(format!("cannot read `{}`: {e}", manifest_path.display()));
            return info;
        }
    };
    let manifest: toml::Table = match toml::from_str(&text) {
        Ok(manifest) => manifest,
        Err(e) => {
            info.state =
                ProjectState::Unreadable(format!("invalid `{}`: {e}", manifest_path.display()));
            return info;
        }
    };
    let text_of = |section: &str, key: &str| {
        manifest
            .get(section)
            .and_then(|section| section.get(key))
            .and_then(toml::Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match text_of("project", "name") {
        Some(name) => info.name = name,
        None => {
            info.state = ProjectState::Unreadable(format!(
                "`{}` has no `[project] name`",
                manifest_path.display()
            ));
            return info;
        }
    }
    info.title = text_of("project", "title")
        .or_else(|| text_of("window", "title"))
        .unwrap_or_else(|| info.name.clone());
    info.description = text_of("project", "description").unwrap_or_default();
    info.language = text_of("project", "language").unwrap_or_default();
    info.engine_version = text_of("project", "engine");
    info.engine_root = engine_root(dir);
    info.thumbnail = [dir.join("thumbnail.png"), dir.join(".ackee/thumbnail.png")]
        .into_iter()
        .find(|path| path.is_file());
    info.space = match text_of("project", "space").as_deref() {
        Some("2d") => Some(Space::TwoD),
        Some("3d") => Some(Space::ThreeD),
        _ => text_of("game", "scene").and_then(|scene| scene_space(&dir.join(scene))),
    };
    info
}

/// What a scene file's camera says the game is. A scene with a 2D camera and no other is 2D;
/// one with a perspective camera is 3D, whatever else it has. The file is searched as text
/// and not parsed: a scene from a newer engine still says which camera it has.
fn scene_space(scene: &Path) -> Option<Space> {
    use std::io::Read;
    /// More than a level's opening: the camera is among a scene's first entities.
    const READ: u64 = 1 << 20;
    let mut text = String::new();
    std::fs::File::open(scene)
        .ok()?
        .take(READ)
        .read_to_string(&mut text)
        .ok()?;
    if text.contains("camera: Some(") {
        Some(Space::ThreeD)
    } else if text.contains("camera_2d: Some(") {
        Some(Space::TwoD)
    } else {
        None
    }
}

/// The engine checkout the project in `dir` builds against.
///
/// A Rust project names it in `Cargo.toml` (the `ackee` path dependency) and a C++ project in
/// `CMakeLists.txt` (`find_package(ackee ... PATHS ...)`). A project with neither, or one that
/// names the SDK some other way (a sample that is a member of the engine's workspace, a graph
/// project), uses the checkout it sits inside, if it sits inside one.
pub fn engine_root(dir: &Path) -> Option<PathBuf> {
    rust_sdk_path(dir)
        .and_then(|sdk| strip_suffix(&sdk, &["sdk", "rust", "ackee"]))
        .or_else(|| cpp_sdk_path(dir).and_then(|sdk| strip_suffix(&sdk, &["sdk", "cpp"])))
        .or_else(|| {
            dir.ancestors()
                .skip(1)
                .find(|above| is_engine_checkout(above))
                .map(Path::to_path_buf)
        })
}

/// `[dependencies] ackee = { path = "..." }` in the project's `Cargo.toml`, made absolute.
fn rust_sdk_path(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let cargo: toml::Table = toml::from_str(&text).ok()?;
    let path = cargo
        .get("dependencies")?
        .get("ackee")?
        .get("path")?
        .as_str()?;
    Some(tidy(&dir.join(path)))
}

/// The folder after `PATHS` in the project's `find_package(ackee ...)`, made absolute.
fn cpp_sdk_path(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("CMakeLists.txt")).ok()?;
    let call = &text[text.find("find_package(ackee")?..];
    let call = &call[..call.find(')')?];
    let after = call[call.find("PATHS")? + "PATHS".len()..].trim_start();
    let path = match after.strip_prefix('"') {
        Some(quoted) => &quoted[..quoted.find('"')?],
        None => after.split_whitespace().next()?,
    };
    let path = path
        .replace("${CMAKE_CURRENT_LIST_DIR}", &dir.to_string_lossy())
        .replace("${CMAKE_CURRENT_SOURCE_DIR}", &dir.to_string_lossy());
    if path.contains("${") {
        // A variable only CMake can resolve.
        return None;
    }
    Some(tidy(&dir.join(path)))
}

/// `path` without its `.` and `..` parts, resolved by name alone so that a folder which is not
/// there keeps a readable name.
fn tidy(path: &Path) -> PathBuf {
    let mut tidy = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                tidy.pop();
            }
            other => tidy.push(other),
        }
    }
    tidy
}

/// `path` without the folders `suffix` names, when it ends in them.
fn strip_suffix(path: &Path, suffix: &[&str]) -> Option<PathBuf> {
    let mut rest = path;
    for name in suffix.iter().rev() {
        if rest.file_name()?.to_str()? != *name {
            return None;
        }
        rest = rest.parent()?;
    }
    Some(rest.to_path_buf())
}

/// Folders a scan does not look inside: build output, version control and the editor's own.
const SKIPPED: &[&str] = &["target", "build", "dist", "node_modules"];

/// Every project under `dir`, itself included, no more than `depth` folders down, in name
/// order. A project is a folder with an `ackee.toml`; what is inside one is not searched, since
/// a project does not hold projects.
pub fn scan(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    scan_into(dir, depth, &mut found);
    found
}

fn scan_into(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if dir.join(MANIFEST_FILE).is_file() {
        found.push(dir.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && !SKIPPED.contains(&name.as_ref())
        })
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    for folder in folders {
        scan_into(&folder, depth - 1, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_dir;

    fn project(dir: &Path, manifest: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
    }

    #[test]
    fn a_project_is_read_from_its_project_section() {
        let dir = temp_dir("inspect_ok");
        let game = dir.join("my_game");
        project(
            &game,
            "[project]\nname = \"my_game\"\nlanguage = \"rust\"\ntitle = \"My Game\"\n\
             description = \"A game about a launcher.\"\nengine = \"0.1.0\"\n\n\
             [window]\ntitle = \"Window Title\"\n",
        );
        let info = inspect(&game);
        assert_eq!(info.state, ProjectState::Ok);
        assert_eq!(info.name, "my_game");
        assert_eq!(info.title, "My Game");
        assert_eq!(info.description, "A game about a launcher.");
        assert_eq!(info.language, "rust");
        assert_eq!(info.engine_version.as_deref(), Some("0.1.0"));
        assert_eq!(info.thumbnail, None);

        // Without `[project] title` the window's title stands in, and then the name.
        project(
            &game,
            "[project]\nname = \"my_game\"\nlanguage = \"cpp\"\n[window]\ntitle = \"Window Title\"\n",
        );
        assert_eq!(inspect(&game).title, "Window Title");
        project(&game, "[project]\nname = \"my_game\"\nlanguage = \"cpp\"\n");
        let info = inspect(&game);
        assert_eq!(info.title, "my_game");
        assert_eq!(info.engine_version, None);

        // The editor's picture is used until the project has one of its own.
        std::fs::create_dir_all(game.join(".ackee")).unwrap();
        std::fs::write(game.join(".ackee/thumbnail.png"), "").unwrap();
        assert_eq!(
            inspect(&game).thumbnail,
            Some(game.join(".ackee/thumbnail.png"))
        );
        std::fs::write(game.join("thumbnail.png"), "").unwrap();
        assert_eq!(inspect(&game).thumbnail, Some(game.join("thumbnail.png")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_project_is_2d_or_3d_by_its_word_or_its_scenes_camera() {
        let dir = temp_dir("inspect_space");
        let game = dir.join("game");
        let manifest = |extra: &str| {
            format!(
                "[project]\nname = \"g\"\nlanguage = \"rust\"\n{extra}\n[game]\nscene = \"level.ron\"\n"
            )
        };
        project(&game, &manifest(""));
        assert_eq!(inspect(&game).space, None, "no scene yet, and no word");

        std::fs::write(
            game.join("level.ron"),
            "(entities: [(name: Some(\"Camera\"), camera_2d: Some((height: 18.0)))])",
        )
        .unwrap();
        assert_eq!(inspect(&game).space, Some(Space::TwoD));
        std::fs::write(
            game.join("level.ron"),
            "(entities: [(camera: Some((fov_degrees: 60.0))), (camera_2d: Some((height: 4.0)))])",
        )
        .unwrap();
        assert_eq!(
            inspect(&game).space,
            Some(Space::ThreeD),
            "a perspective camera wins"
        );
        std::fs::write(game.join("level.ron"), "(entities: [])").unwrap();
        assert_eq!(inspect(&game).space, None);

        // The project's own word is taken over its scene.
        project(&game, &manifest("space = \"2d\""));
        assert_eq!(inspect(&game).space, Some(Space::TwoD));
        assert_eq!(Space::TwoD.name(), "2d");
        assert_eq!(Space::ThreeD.name(), "3d");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 93a's test: a project whose manifest has sections this engine does not know still lists.
    #[test]
    fn a_project_from_a_newer_engine_still_lists() {
        let dir = temp_dir("inspect_newer");
        let game = dir.join("from_the_future");
        let manifest = "[project]\nname = \"from_the_future\"\nlanguage = \"zig\"\n\
                        engine = \"9.4.0\"\nrating = 5\n\n[window]\nmode = \"holographic\"\n\n\
                        [quantum]\nentangled = true\n\n[[cloud.regions]]\nname = \"moon\"\n";
        project(&game, manifest);
        assert!(
            ackee_project::Manifest::parse(manifest).is_err(),
            "this engine's own reader refuses it, which is the point"
        );
        let info = inspect(&game);
        assert_eq!(info.state, ProjectState::Ok);
        assert_eq!(info.language, "zig");
        assert_eq!(info.engine_version.as_deref(), Some("9.4.0"));
        assert_eq!(info.title, "from_the_future");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 93a's test: a project whose folder is gone lists as missing, not as an error.
    #[test]
    fn a_missing_or_broken_project_is_a_state_not_an_error() {
        let dir = temp_dir("inspect_missing");
        let gone = inspect(&dir.join("moved_away"));
        assert_eq!(gone.state, ProjectState::Missing);
        assert_eq!(gone.name, "moved_away", "it keeps the name its folder had");
        assert_eq!(gone.state.name(), "missing");

        // A folder that is there without a manifest is missing too.
        std::fs::create_dir_all(dir.join("emptied")).unwrap();
        assert_eq!(inspect(&dir.join("emptied")).state, ProjectState::Missing);

        project(&dir.join("broken"), "[project\nname = ");
        let broken = inspect(&dir.join("broken"));
        assert!(
            matches!(&broken.state, ProjectState::Unreadable(why) if why.contains("invalid")),
            "{:?}",
            broken.state
        );
        assert_eq!(broken.name, "broken");

        project(&dir.join("nameless"), "[window]\ntitle = \"x\"\n");
        let nameless = inspect(&dir.join("nameless"));
        assert!(
            matches!(&nameless.state, ProjectState::Unreadable(why) if why.contains("name")),
            "{:?}",
            nameless.state
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_engine_is_read_from_the_build_files() {
        let dir = temp_dir("inspect_engine");
        let manifest = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";

        // Rust, as `ackee new` writes it: an absolute path dependency.
        let rust = dir.join("rust_game");
        project(&rust, manifest);
        std::fs::write(
            rust.join("Cargo.toml"),
            "[package]\nname = \"g\"\n\n[dependencies]\n\
             ackee = { path = \"D:/engines/ackee/sdk/rust/ackee\" }\n",
        )
        .unwrap();
        if cfg!(windows) {
            assert_eq!(
                inspect(&rust).engine_root,
                Some(PathBuf::from("D:/engines/ackee")),
                "an engine that is not there is still named"
            );
        }

        // Rust with a relative path, as a project kept beside its engine has.
        std::fs::write(
            rust.join("Cargo.toml"),
            "[dependencies]\nackee = { path = \"../engine/sdk/rust/ackee\" }\n",
        )
        .unwrap();
        assert_eq!(engine_root(&rust), Some(dir.join("engine")));

        // A path that is not the SDK's is not an engine.
        std::fs::write(
            rust.join("Cargo.toml"),
            "[dependencies]\nackee = { path = \"../somewhere/else\" }\n",
        )
        .unwrap();
        assert_eq!(engine_root(&rust), None);

        // C++, as `ackee new` writes it, and as a sample writes it.
        let cpp = dir.join("cpp_game");
        project(&cpp, manifest);
        std::fs::write(
            cpp.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.28)\nproject(g CXX)\n\
             find_package(ackee CONFIG REQUIRED PATHS \"../engine/sdk/cpp\" NO_DEFAULT_PATH)\n",
        )
        .unwrap();
        assert_eq!(engine_root(&cpp), Some(dir.join("engine")));
        std::fs::write(
            cpp.join("CMakeLists.txt"),
            "find_package(ackee CONFIG REQUIRED\n  PATHS \"${CMAKE_CURRENT_LIST_DIR}/../engine/sdk/cpp\"\n  NO_DEFAULT_PATH)\n",
        )
        .unwrap();
        assert_eq!(engine_root(&cpp), Some(dir.join("engine")));
        std::fs::write(
            cpp.join("CMakeLists.txt"),
            "find_package(ackee CONFIG REQUIRED PATHS \"${ACKEE_ROOT}/sdk/cpp\")\n",
        )
        .unwrap();
        assert_eq!(engine_root(&cpp), None, "a variable only CMake knows");

        // A project inside a checkout that names no path uses that checkout.
        let engine = dir.join("checkout");
        std::fs::create_dir_all(engine.join("sdk/rust/ackee")).unwrap();
        std::fs::create_dir_all(engine.join("sdk/cpp")).unwrap();
        std::fs::write(engine.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
        std::fs::write(engine.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
        let sample = engine.join("samples/blaster_rust");
        project(&sample, manifest);
        std::fs::write(
            sample.join("Cargo.toml"),
            "[dependencies]\nackee.workspace = true\n",
        )
        .unwrap();
        assert_eq!(inspect(&sample).engine_root, Some(engine.clone()));
        let graph = engine.join("samples/doors_graph");
        project(
            &graph,
            "[project]\nname = \"doors\"\nlanguage = \"graph\"\n",
        );
        assert_eq!(inspect(&graph).engine_root, Some(engine));

        // And one with no engine anywhere has none.
        let alone = dir.join("alone");
        project(&alone, manifest);
        assert_eq!(inspect(&alone).engine_root, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_scan_finds_projects_and_stays_out_of_build_folders() {
        let dir = temp_dir("inspect_scan");
        let manifest = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";
        project(&dir.join("b_game"), manifest);
        project(&dir.join("a_game"), manifest);
        project(&dir.join("studio/deep/c_game"), manifest);
        project(&dir.join("studio/deep/deeper/d_game"), manifest);
        // Not projects, or not looked into.
        project(&dir.join("a_game/nested_game"), manifest);
        project(&dir.join("target/debug/copied_game"), manifest);
        project(&dir.join(".hidden/secret_game"), manifest);
        std::fs::create_dir_all(dir.join("empty")).unwrap();

        let names = |depth| -> Vec<String> {
            scan(&dir, depth)
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names(3), ["a_game", "b_game", "c_game"]);
        assert_eq!(names(4), ["a_game", "b_game", "c_game", "d_game"]);
        assert_eq!(names(1), ["a_game", "b_game"]);
        assert!(names(0).is_empty());

        // A project scanned directly is itself.
        assert_eq!(scan(&dir.join("a_game"), 0), [dir.join("a_game")]);
        assert!(scan(&dir.join("nowhere"), 3).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

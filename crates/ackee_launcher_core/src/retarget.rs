//! Pointing a project at another engine (Phase 93f).
//!
//! A project names its engine in one place per language: the `ackee` path dependency in a Rust
//! project's `Cargo.toml`, and `find_package(ackee ... PATHS ...)` in a C++ project's
//! `CMakeLists.txt`. When the engine moves, or the project should build against another one,
//! that one path is rewritten here, and `[project] engine` in `ackee.toml` with it. Everything
//! else in the files is left exactly as it was, comments and spacing included.
//!
//! A file whose path cannot be recognised (the dependency taken some other way, the
//! `find_package` call rewritten by hand) is not guessed at. Nothing is written, and the error
//! names the line to change.

use std::path::Path;

use ackee_project::MANIFEST_FILE;

/// What [`retarget`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Retargeted {
    /// The files it rewrote, by name, in the order `Cargo.toml`, `CMakeLists.txt`,
    /// `ackee.toml`.
    pub changed: Vec<String>,
}

/// A path with forward slashes, as both build files take one on every platform.
fn forward(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

/// Points the project in `dir` at the engine checkout `engine_root`, and records
/// `engine_version` as the engine that last saved it where one is given.
///
/// Every file is worked out before any is written, so a project is either retargeted or
/// untouched.
pub fn retarget(
    dir: &Path,
    engine_root: &Path,
    engine_version: Option<&str>,
) -> Result<Retargeted, String> {
    let read = |name: &str| match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read `{}`: {e}", dir.join(name).display())),
    };
    let manifest = read(MANIFEST_FILE)?.ok_or_else(|| {
        format!(
            "`{}` has no `{MANIFEST_FILE}`: it is not an Ackee project",
            dir.display()
        )
    })?;
    let language = project_language(&manifest)?;
    let engine = forward(engine_root);

    let mut writes: Vec<(&str, String, String)> = Vec::new();
    match read("Cargo.toml")? {
        Some(cargo) => match rust_cargo(&cargo, &format!("{engine}/sdk/rust/ackee")) {
            Ok(new) => writes.push(("Cargo.toml", cargo, new)),
            // A C++ or graph project may keep a Cargo.toml for something else.
            Err(_) if language != "rust" => {}
            Err(e) => return Err(e),
        },
        None if language == "rust" => {
            return Err(format!(
                "`{}` is a Rust project with no `Cargo.toml`",
                dir.display()
            ));
        }
        None => {}
    }
    match read("CMakeLists.txt")? {
        Some(cmake) => match cpp_cmake(&cmake, &format!("{engine}/sdk/cpp")) {
            Ok(new) => writes.push(("CMakeLists.txt", cmake, new)),
            Err(_) if language != "cpp" => {}
            Err(e) => return Err(e),
        },
        None if language == "cpp" => {
            return Err(format!(
                "`{}` is a C++ project with no `CMakeLists.txt`",
                dir.display()
            ));
        }
        None => {}
    }
    if let Some(version) = engine_version {
        let new = manifest_engine(&manifest, version)?;
        writes.push((MANIFEST_FILE, manifest, new));
    }

    let mut done = Retargeted::default();
    for (name, old, new) in writes {
        if old != new {
            let path = dir.join(name);
            std::fs::write(&path, new)
                .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
            done.changed.push(name.to_owned());
        }
    }
    Ok(done)
}

/// `[project] language` as the manifest writes it.
fn project_language(manifest: &str) -> Result<String, String> {
    let table: toml::Table =
        toml::from_str(manifest).map_err(|e| format!("invalid `{MANIFEST_FILE}`: {e}"))?;
    Ok(table
        .get("project")
        .and_then(|project| project.get("language"))
        .and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// The line of `text` that `needle` first appears on, from 1, and the line itself.
fn line_of<'a>(text: &'a str, needle: &str) -> Option<(usize, &'a str)> {
    text.lines()
        .enumerate()
        .find(|(_, line)| line.contains(needle))
        .map(|(index, line)| (index + 1, line.trim()))
}

/// The line of a `Cargo.toml` that takes the `ackee` crate: one whose key is `ackee`, not one
/// that only mentions the word, as a comment may.
fn dependency_line(cargo: &str) -> Option<(usize, &str)> {
    cargo
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .find(|(_, line)| {
            line.strip_prefix("ackee")
                .is_some_and(|rest| rest.starts_with([' ', '=', '.']))
                || *line == "[dependencies.ackee]"
        })
}

/// A Rust project's `Cargo.toml` with its `ackee` dependency at `sdk`.
pub fn rust_cargo(cargo: &str, sdk: &str) -> Result<String, String> {
    let wanted = format!("ackee = {{ path = \"{sdk}\" }}");
    let mut document: toml_edit::DocumentMut = cargo
        .parse()
        .map_err(|e| format!("invalid `Cargo.toml`: {e}"))?;
    let dependency = document
        .get_mut("dependencies")
        .and_then(|dependencies| dependencies.get_mut("ackee"))
        // Asking a table for a key it lacks gives an empty item, not nothing.
        .filter(|dependency| !dependency.is_none());
    let Some(dependency) = dependency else {
        return Err(format!(
            "`Cargo.toml` has no `ackee` dependency: add `{wanted}` under `[dependencies]`"
        ));
    };
    let path = match dependency {
        toml_edit::Item::Value(toml_edit::Value::InlineTable(table)) => table.get_mut("path"),
        toml_edit::Item::Table(table) => table.get_mut("path").and_then(|item| item.as_value_mut()),
        _ => None,
    };
    match path {
        Some(path) if path.is_str() => {
            // Keep what follows the value on its line (a comment), as the rest is kept.
            let decor = path.decor().clone();
            *path = toml_edit::Value::from(sdk);
            *path.decor_mut() = decor;
            Ok(document.to_string())
        }
        _ => {
            let (number, line) = dependency_line(cargo).unwrap_or((0, ""));
            Err(format!(
                "`Cargo.toml` line {number} takes the `ackee` crate without a path (`{line}`): \
                 change it to `{wanted}`"
            ))
        }
    }
}

/// A C++ project's `CMakeLists.txt` with its `find_package(ackee ... PATHS ...)` at `sdk`.
pub fn cpp_cmake(cmake: &str, sdk: &str) -> Result<String, String> {
    let wanted = format!("find_package(ackee CONFIG REQUIRED PATHS \"{sdk}\" NO_DEFAULT_PATH)");
    let Some(call_start) = cmake.find("find_package(ackee") else {
        return Err(format!(
            "`CMakeLists.txt` has no `find_package(ackee ...)`: add `{wanted}`"
        ));
    };
    let unrecognised = || {
        let (number, line) = line_of(cmake, "find_package(ackee").unwrap_or((0, ""));
        format!(
            "`CMakeLists.txt` line {number} finds the `ackee` package without a quoted `PATHS` \
             folder (`{line}`): change it to `{wanted}`"
        )
    };
    let call_end = cmake[call_start..]
        .find(')')
        .map(|end| call_start + end)
        .ok_or_else(unrecognised)?;
    let paths = cmake[call_start..call_end]
        .find("PATHS")
        .map(|at| call_start + at + "PATHS".len())
        .ok_or_else(unrecognised)?;
    let after = &cmake[paths..call_end];
    let open = after.len() - after.trim_start().len();
    if !after[open..].starts_with('"') {
        return Err(unrecognised());
    }
    let value_start = paths + open + 1;
    let value_end = cmake[value_start..call_end]
        .find('"')
        .map(|end| value_start + end)
        .ok_or_else(unrecognised)?;
    Ok(format!(
        "{}{sdk}{}",
        &cmake[..value_start],
        &cmake[value_end..]
    ))
}

/// `ackee.toml` with `[project] engine` as `version`, and nothing else moved.
pub fn manifest_engine(manifest: &str, version: &str) -> Result<String, String> {
    let mut document: toml_edit::DocumentMut = manifest
        .parse()
        .map_err(|e| format!("invalid `{MANIFEST_FILE}`: {e}"))?;
    let project = document
        .get_mut("project")
        .and_then(|project| project.as_table_like_mut())
        .ok_or_else(|| format!("`{MANIFEST_FILE}` has no `[project]` section"))?;
    match project
        .get_mut("engine")
        .and_then(|item| item.as_value_mut())
    {
        Some(engine) => {
            let decor = engine.decor().clone();
            *engine = toml_edit::Value::from(version);
            *engine.decor_mut() = decor;
        }
        None => {
            project.insert("engine", toml_edit::value(version));
        }
    }
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::engine_root;
    use crate::store::temp_dir;

    const CARGO: &str = "[package]\nname = \"my_game\"\nedition = \"2024\"\n\n[lib]\n\
                         crate-type = [\"cdylib\"]\n\n[dependencies]\n\
                         # The engine's SDK.\n\
                         ackee = { path = \"D:/old/engine/sdk/rust/ackee\" } # keep me\n\
                         serde = \"1.0\"\n\n[workspace]\n";
    const CMAKE: &str = "cmake_minimum_required(VERSION 3.28)\nproject(my_game CXX)\n\n\
                         find_package(ackee CONFIG REQUIRED PATHS \"D:/old/engine/sdk/cpp\" NO_DEFAULT_PATH)\n\n\
                         ackee_add_module(my_game SOURCES src/rotator.cpp)\n";

    #[test]
    fn only_the_one_path_changes_in_each_file() {
        let cargo = rust_cargo(CARGO, "E:/new/engine/sdk/rust/ackee").unwrap();
        assert_eq!(
            cargo,
            CARGO.replace("D:/old/engine", "E:/new/engine"),
            "comments, order and spacing are kept"
        );
        // A dependency written as a table of its own.
        let table = "[dependencies.ackee]\npath = \"../engine/sdk/rust/ackee\"\nfeatures = []\n";
        assert_eq!(
            rust_cargo(table, "E:/new/sdk/rust/ackee").unwrap(),
            "[dependencies.ackee]\npath = \"E:/new/sdk/rust/ackee\"\nfeatures = []\n"
        );

        let cmake = cpp_cmake(CMAKE, "E:/new/engine/sdk/cpp").unwrap();
        assert_eq!(cmake, CMAKE.replace("D:/old/engine", "E:/new/engine"));
        // The call over several lines, as the samples write it.
        let spread = "find_package(ackee CONFIG REQUIRED\n    PATHS \"${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp\"\n    NO_DEFAULT_PATH)\n";
        assert_eq!(
            cpp_cmake(spread, "E:/new/sdk/cpp").unwrap(),
            "find_package(ackee CONFIG REQUIRED\n    PATHS \"E:/new/sdk/cpp\"\n    NO_DEFAULT_PATH)\n"
        );

        let manifest = "# My game.\n[project]\nname = \"my_game\"\nlanguage = \"rust\"\n\
                        engine = \"0.1.0\" # last saved by\n\n[window]\nwidth = 1280\n";
        assert_eq!(
            manifest_engine(manifest, "0.2.0").unwrap(),
            manifest.replace("0.1.0", "0.2.0")
        );
        // A project from before the key gets it, in `[project]`.
        let added =
            manifest_engine("[project]\nname = \"g\"\n\n[window]\nwidth = 1\n", "0.2.0").unwrap();
        assert_eq!(
            added,
            "[project]\nname = \"g\"\nengine = \"0.2.0\"\n\n[window]\nwidth = 1\n"
        );
    }

    /// 93f's test: a `Cargo.toml` or `CMakeLists.txt` edited so the path cannot be recognised
    /// is left untouched, with a message naming the line to change.
    #[test]
    fn a_file_that_cannot_be_recognised_is_refused_by_line() {
        let workspace = "[package]\nname = \"g\"\n\n[dependencies]\nackee.workspace = true\n";
        let error = rust_cargo(workspace, "E:/new/sdk/rust/ackee").unwrap_err();
        assert!(error.contains("line 5"), "{error}");
        assert!(error.contains("ackee.workspace = true"), "{error}");
        assert!(
            error.contains("ackee = { path = \"E:/new/sdk/rust/ackee\" }"),
            "it says what to write: {error}"
        );
        let version = "[dependencies]\nackee = \"0.1\"\n";
        assert!(rust_cargo(version, "x").unwrap_err().contains("line 2"));
        // A comment that mentions the engine is not the line.
        let commented =
            "# Built on ackee.\n[dependencies]\n# ackee package --static\nackee = \"0.1\"\n";
        assert!(rust_cargo(commented, "x").unwrap_err().contains("line 4"));
        let none = "[dependencies]\nserde = \"1\"\n";
        assert!(
            rust_cargo(none, "x")
                .unwrap_err()
                .contains("no `ackee` dependency")
        );
        assert!(
            rust_cargo("[dependencies", "x")
                .unwrap_err()
                .contains("invalid")
        );

        let variable = "project(g)\nset(ENGINE D:/engine)\nfind_package(ackee CONFIG REQUIRED PATHS ${ENGINE}/sdk/cpp)\n";
        let error = cpp_cmake(variable, "E:/new/sdk/cpp").unwrap_err();
        assert!(error.contains("line 3"), "{error}");
        assert!(error.contains("${ENGINE}/sdk/cpp"), "{error}");
        let no_paths = "find_package(ackee CONFIG REQUIRED)\n";
        assert!(cpp_cmake(no_paths, "x").unwrap_err().contains("line 1"));
        assert!(
            cpp_cmake("project(g)\n", "x")
                .unwrap_err()
                .contains("no `find_package(ackee")
        );
    }

    #[test]
    fn a_project_is_retargeted_whole_or_not_at_all() {
        let dir = temp_dir("retarget");
        let manifest = |language: &str| {
            format!(
                "[project]\nname = \"my_game\"\nlanguage = \"{language}\"\nengine = \"0.1.0\"\n"
            )
        };
        let new_engine = dir.join("engines").join("new");

        // Rust.
        let rust = dir.join("rust_game");
        std::fs::create_dir_all(&rust).unwrap();
        std::fs::write(rust.join(MANIFEST_FILE), manifest("rust")).unwrap();
        std::fs::write(rust.join("Cargo.toml"), CARGO).unwrap();
        let done = retarget(&rust, &new_engine, Some("0.2.0")).unwrap();
        assert_eq!(done.changed, ["Cargo.toml", "ackee.toml"]);
        assert_eq!(engine_root(&rust), Some(new_engine.clone()));
        assert!(
            std::fs::read_to_string(rust.join(MANIFEST_FILE))
                .unwrap()
                .contains("engine = \"0.2.0\"")
        );
        // Again changes nothing, and without a version the manifest is left alone.
        assert!(
            retarget(&rust, &new_engine, Some("0.2.0"))
                .unwrap()
                .changed
                .is_empty()
        );
        assert!(
            retarget(&rust, &new_engine, None)
                .unwrap()
                .changed
                .is_empty()
        );

        // C++.
        let cpp = dir.join("cpp_game");
        std::fs::create_dir_all(&cpp).unwrap();
        std::fs::write(cpp.join(MANIFEST_FILE), manifest("cpp")).unwrap();
        std::fs::write(cpp.join("CMakeLists.txt"), CMAKE).unwrap();
        let done = retarget(&cpp, &new_engine, None).unwrap();
        assert_eq!(done.changed, ["CMakeLists.txt"]);
        assert_eq!(engine_root(&cpp), Some(new_engine.clone()));

        // A graph project names no path: only the note of the engine changes.
        let graph = dir.join("graph_game");
        std::fs::create_dir_all(&graph).unwrap();
        std::fs::write(graph.join(MANIFEST_FILE), manifest("graph")).unwrap();
        assert_eq!(
            retarget(&graph, &new_engine, Some("0.2.0"))
                .unwrap()
                .changed,
            [MANIFEST_FILE]
        );

        // A Rust project whose Cargo.toml cannot be recognised: nothing is written, not even
        // the manifest, which could have been.
        let broken = dir.join("broken_game");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(MANIFEST_FILE), manifest("rust")).unwrap();
        let odd = "[dependencies]\nackee.workspace = true\n";
        std::fs::write(broken.join("Cargo.toml"), odd).unwrap();
        let error = retarget(&broken, &new_engine, Some("0.2.0")).unwrap_err();
        assert!(error.contains("line 2"), "{error}");
        assert_eq!(
            std::fs::read_to_string(broken.join("Cargo.toml")).unwrap(),
            odd
        );
        assert_eq!(
            std::fs::read_to_string(broken.join(MANIFEST_FILE)).unwrap(),
            manifest("rust")
        );

        // Not a project, and a Rust project with no Cargo.toml.
        assert!(
            retarget(&dir.join("engines"), &new_engine, None)
                .unwrap_err()
                .contains("not an Ackee project")
        );
        std::fs::remove_file(rust.join("Cargo.toml")).unwrap();
        assert!(
            retarget(&rust, &new_engine, None)
                .unwrap_err()
                .contains("no `Cargo.toml`")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

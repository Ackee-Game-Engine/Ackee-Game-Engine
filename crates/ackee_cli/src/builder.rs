//! Building projects: Cargo for Rust, CMake for C++, and the OrchestrateLang compiler then Cargo
//! for OrchestrateLang programs (see [`crate::orchestrate`]). Graph projects have no library;
//! building one compiles its graph modules to report their errors.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use ackee_project::{Language, Project, normalize};

/// Minimum Rust edition for gameplay modules.
const MIN_EDITION: u32 = 2024;

/// Debug builds for development (hot reload), release builds for shipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Debug,
    Release,
}

/// Builds the project and returns its module libraries, in load order: the project's module
/// (none for a graph project, whose graphs are checked instead), then its OrchestrateLang
/// layer if it has one.
pub fn build(project: &Project) -> Result<Vec<PathBuf>, String> {
    build_profile(project, Profile::Debug)
}

pub fn build_profile(project: &Project, profile: Profile) -> Result<Vec<PathBuf>, String> {
    let mut modules = Vec::new();
    match project.manifest.project.language {
        Language::Rust => modules.push(build_rust(project, profile)?),
        Language::Cpp => modules.push(build_cpp(project, profile)?),
        // The OrchestrateLang module is the project's module; built below.
        Language::Graph | Language::Orchestrate => {}
    }
    if project.orchestrate_module().is_some() {
        modules.push(crate::orchestrate::build(project, profile)?);
    }
    if project.manifest.project.language == Language::Graph {
        check_graphs(project, &modules)?;
    }
    Ok(modules)
}

/// Loads a graph project's graph modules the way the player does (after `modules`), failing
/// with every compile error.
pub fn check_graphs(project: &Project, modules: &[PathBuf]) -> Result<(), String> {
    let mut app = ackee_engine::App::new();
    for module in modules {
        app.load_module(module)
            .map_err(|e| format!("module `{}`: {e}", module.display()))?;
    }
    for (name, dir) in project.graph_modules() {
        app.load_graph_module(&name, &dir)
            .map_err(|e| format!("graph module `{name}`: {e}"))?;
    }
    Ok(())
}

fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    edition: String,
    manifest_path: PathBuf,
}

/// The Cargo package name of a Rust project.
pub fn rust_package_name(project: &Project) -> Result<String, String> {
    Ok(rust_package(project)?.name)
}

/// Fails unless the project's package uses edition 2024 or newer. Runs before any compilation.
pub fn check_rust_edition(project: &Project) -> Result<(), String> {
    let package = rust_package(project)?;
    let manifest = project.dir.join("Cargo.toml");
    let edition: u32 = package.edition.parse().unwrap_or(2015);
    if edition < MIN_EDITION {
        return Err(format!(
            "`{}` uses Rust edition {edition}, but Ackee gameplay modules require edition {MIN_EDITION} or newer.\n\
             fix: set `edition = \"{MIN_EDITION}\"` in {}",
            package.name,
            manifest.display()
        ));
    }
    Ok(())
}

fn rust_package(project: &Project) -> Result<Package, String> {
    let manifest = project.dir.join("Cargo.toml");
    let output = cargo()
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(&manifest)
        .output()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("unexpected cargo metadata output: {e}"))?;
    metadata
        .packages
        .into_iter()
        .find(|p| normalize(&p.manifest_path).ok().as_deref() == Some(manifest.as_path()))
        .ok_or_else(|| format!("`{}` does not define a package", manifest.display()))
}

#[derive(Deserialize)]
struct CargoMessage {
    reason: String,
    #[serde(default)]
    manifest_path: Option<PathBuf>,
    #[serde(default)]
    target: Option<CargoTarget>,
    #[serde(default)]
    filenames: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct CargoTarget {
    crate_types: Vec<String>,
}

fn build_rust(project: &Project, profile: Profile) -> Result<PathBuf, String> {
    check_rust_edition(project)?;
    build_cargo_module(&project.dir.join("Cargo.toml"), profile)
}

/// Builds the Cargo package at `manifest` (a normalized path) and returns its `cdylib`.
pub fn build_cargo_module(manifest: &Path, profile: Profile) -> Result<PathBuf, String> {
    let manifest = normalize(manifest).map_err(|e| format!("`{}`: {e}", manifest.display()))?;
    let mut command = cargo();
    command.args(["build", "--message-format=json-render-diagnostics"]);
    if profile == Profile::Release {
        command.arg("--release");
    }
    let mut child = command
        .arg("--manifest-path")
        .arg(&manifest)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run cargo: {e}"))?;

    let mut module = None;
    let stdout = child.stdout.take().expect("piped");
    for line in BufReader::new(stdout).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let Ok(message) = serde_json::from_str::<CargoMessage>(&line) else {
            continue;
        };
        if message.reason != "compiler-artifact" {
            continue;
        }
        let is_project = message
            .manifest_path
            .as_deref()
            .and_then(|p| normalize(p).ok())
            .as_deref()
            == Some(manifest.as_path());
        let is_cdylib = message
            .target
            .is_some_and(|t| t.crate_types.iter().any(|c| c == "cdylib"));
        if is_project && is_cdylib {
            module = message
                .filenames
                .into_iter()
                .find(|f| f.to_string_lossy().ends_with(std::env::consts::DLL_SUFFIX));
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("cargo build failed".into());
    }
    module.ok_or_else(|| {
        format!(
            "cargo built no cdylib for `{}`; set `crate-type = [\"cdylib\"]` under [lib]",
            manifest.display()
        )
    })
}

fn build_cpp(project: &Project, profile: Profile) -> Result<PathBuf, String> {
    // Separate trees, so single-config generators (Makefiles, Ninja) get the right build type.
    let (build_dir, config) = match profile {
        Profile::Debug => (project.dir.join("build"), "Debug"),
        Profile::Release => (project.dir.join("build-release"), "Release"),
    };
    if !build_dir.join("CMakeCache.txt").is_file() {
        run(
            Command::new("cmake")
                .arg("-S")
                .arg(&project.dir)
                .arg("-B")
                .arg(&build_dir)
                .arg(format!("-DCMAKE_BUILD_TYPE={config}")),
            "cmake configure",
        )?;
    }
    run(
        Command::new("cmake").arg("--build").arg(&build_dir).args([
            "--config",
            config,
            "--parallel",
        ]),
        "cmake build",
    )?;
    let name = &project.manifest.project.name;
    let module = build_dir
        .join("bin")
        .join(format!("{name}{}", std::env::consts::DLL_SUFFIX));
    if module.is_file() {
        Ok(module)
    } else {
        Err(format!(
            "expected `{}` after building; does CMakeLists.txt call `ackee_add_module({name} ...)`?",
            module.display()
        ))
    }
}

/// Builds a C++ project as a static library (release) in `build_dir` and returns the directory
/// holding it.
pub fn build_cpp_static(project: &Project, build_dir: &std::path::Path) -> Result<PathBuf, String> {
    if !build_dir.join("CMakeCache.txt").is_file() {
        run(
            Command::new("cmake")
                .arg("-S")
                .arg(&project.dir)
                .arg("-B")
                .arg(build_dir)
                .args(["-DCMAKE_BUILD_TYPE=Release", "-DACKEE_STATIC_MODULES=ON"]),
            "cmake configure",
        )?;
    }
    run(
        Command::new("cmake").arg("--build").arg(build_dir).args([
            "--config",
            "Release",
            "--parallel",
        ]),
        "cmake build",
    )?;
    let name = &project.manifest.project.name;
    let dir = build_dir.join("bin");
    let library = if cfg!(target_env = "msvc") {
        format!("{name}.lib")
    } else {
        format!("lib{name}.a")
    };
    if dir.join(&library).is_file() {
        Ok(dir)
    } else {
        Err(format!(
            "expected `{}` after building; does CMakeLists.txt call `ackee_add_module({name} ...)`?",
            dir.join(library).display()
        ))
    }
}

fn run(command: &mut Command, what: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("failed to run {what}: {e} (is CMake installed?)"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed"))
    }
}

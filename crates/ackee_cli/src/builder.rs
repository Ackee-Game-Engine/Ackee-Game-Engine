//! Building projects: Cargo for Rust, CMake for C++. Graph projects have no library; building
//! one compiles its graph modules to report their errors.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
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

/// Builds the project and returns the path of its module library (`None` for a graph
/// project, whose graphs are checked instead).
pub fn build(project: &Project) -> Result<Option<PathBuf>, String> {
    build_profile(project, Profile::Debug)
}

pub fn build_profile(project: &Project, profile: Profile) -> Result<Option<PathBuf>, String> {
    match project.manifest.project.language {
        Language::Rust => build_rust(project, profile).map(Some),
        Language::Cpp => build_cpp(project, profile).map(Some),
        Language::Graph => check_graphs(project).map(|()| None),
    }
}

/// Loads a graph project's graph modules the way the player does, failing with every
/// compile error.
pub fn check_graphs(project: &Project) -> Result<(), String> {
    let mut app = ackee_engine::App::new();
    for (name, dir) in project.graph_modules() {
        app.load_graph_module(&name, &dir)
            .map_err(|e| format!("graph module `{name}`: {e}"))?;
    }
    Ok(())
}

fn cargo() -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    for_macos_minimum(&mut command);
    command
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    target_directory: PathBuf,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    edition: String,
    manifest_path: PathBuf,
    #[serde(default)]
    targets: Vec<PackageTarget>,
}

#[derive(Deserialize)]
struct PackageTarget {
    name: String,
    #[serde(default)]
    crate_types: Vec<String>,
}

/// Where Cargo builds a Rust project and what its module library is called.
#[derive(Debug, Clone)]
pub struct RustLayout {
    /// Cargo's target directory, after `CARGO_TARGET_DIR`, `build.target-dir` and workspaces.
    pub target_directory: PathBuf,
    /// The name of the package's `cdylib` target, if it has one.
    pub lib_name: Option<String>,
}

/// Asks Cargo where a Rust project builds to, without building it.
pub fn rust_layout(project: &Project) -> Result<RustLayout, String> {
    let (metadata, package) = rust_metadata(project)?;
    let lib_name = package
        .targets
        .into_iter()
        .find(|t| t.crate_types.iter().any(|c| c == "cdylib"))
        .map(|t| t.name);
    Ok(RustLayout {
        target_directory: metadata.target_directory,
        lib_name,
    })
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
    rust_metadata(project).map(|(_, package)| package)
}

fn rust_metadata(project: &Project) -> Result<(Metadata, Package), String> {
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
    let mut metadata: Metadata = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("unexpected cargo metadata output: {e}"))?;
    let index = metadata
        .packages
        .iter()
        .position(|p| normalize(&p.manifest_path).ok().as_deref() == Some(manifest.as_path()))
        .ok_or_else(|| format!("`{}` does not define a package", manifest.display()))?;
    let package = metadata.packages.swap_remove(index);
    Ok((metadata, package))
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
    let manifest = project.dir.join("Cargo.toml");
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
///
/// `configure` adds arguments to CMake's first configure: an iOS build's toolchain settings
/// (Phase 100A5).
pub fn build_cpp_static_with(
    project: &Project,
    build_dir: &std::path::Path,
    configure: &[String],
) -> Result<PathBuf, String> {
    if !build_dir.join("CMakeCache.txt").is_file() {
        run(
            Command::new("cmake")
                .arg("-S")
                .arg(&project.dir)
                .arg("-B")
                .arg(build_dir)
                .args(["-DCMAKE_BUILD_TYPE=Release", "-DACKEE_STATIC_MODULES=ON"])
                .args(configure),
            "cmake configure",
        )
        .inspect_err(|_| {
            // Left behind, it would be taken for a configured build the next time.
            let _ = std::fs::remove_file(build_dir.join("CMakeCache.txt"));
        })?;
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
    for_macos_minimum(command);
    let status = command
        .status()
        .map_err(|e| format!("failed to run {what}: {e} (is CMake installed?)"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed"))
    }
}

/// Builds a game's code for the oldest macOS Ackee supports, unless the developer set a
/// deployment target of their own. Cargo, rustc and CMake all read the variable; it means
/// nothing to a build for another platform.
pub(crate) fn for_macos_minimum(command: &mut Command) {
    if std::env::var_os("MACOSX_DEPLOYMENT_TARGET").is_none() {
        command.env("MACOSX_DEPLOYMENT_TARGET", ackee_project::MACOS_MINIMUM);
    }
}

//! Building projects: Cargo for Rust, CMake for C++.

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

/// Builds the project and returns the path of its module library.
pub fn build(project: &Project) -> Result<PathBuf, String> {
    build_profile(project, Profile::Debug)
}

pub fn build_profile(project: &Project, profile: Profile) -> Result<PathBuf, String> {
    match project.manifest.project.language {
        Language::Rust => build_rust(project, profile),
        Language::Cpp => build_cpp(project, profile),
    }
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

/// Fails unless the project's package uses edition 2024 or newer. Runs before any compilation.
pub fn check_rust_edition(project: &Project) -> Result<(), String> {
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
    let package = metadata
        .packages
        .iter()
        .find(|p| normalize(&p.manifest_path).ok().as_deref() == Some(manifest.as_path()))
        .ok_or_else(|| format!("`{}` does not define a package", manifest.display()))?;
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

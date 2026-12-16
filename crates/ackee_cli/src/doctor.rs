//! `ackee doctor`: what this machine is missing for this engine (Phase 93b).
//!
//! It checks and never installs. Each thing it looks at becomes one finding: ok, a warning
//! (something optional is absent, or something could not be measured) or missing (something
//! needed is absent or too old), with one line on how to fix it. The Ackee Launcher shows the
//! same findings, read from `--json`.
//!
//! Later phases add their own checks to [`findings`]: the Linux packages (Phase 90), the
//! Android SDK, NDK and JDK (Phase 100) and Xcode on the Mac (Phase 104).

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_launcher_core::probe::{
    self, DoctorReport, Finding, Status, version_at_least, version_numbers,
};
use ackee_upscale::dlss::files::{self, Installed, Sdk};

use crate::paths;

pub const USAGE: &str = "\
ackee doctor macos|ios [--remote <mac>] [--json]
    Check a Mac for building games for macOS or for iOS and iPadOS (Phase 100A6): this Mac,
    or one reached with `ssh <mac>` (a key, never a password). It reports the macOS and
    Xcode versions, the iOS SDKs, the Rust targets, free disk and memory, and installs
    nothing.
ackee doctor [--json] [--skip <id,id,...>]
    Check this machine for what the engine needs and say how to fix what is missing: the
    Rust toolchain, the C++ build tools and CMake, the engine's own programs, the optional
    libraries (DXC, the Agility SDK, DLSS, Steam), the GPU and free disk space. Nothing is
    installed or changed. --skip leaves checks out by id (`gpu` takes seconds on D3D12).
    The exit status is non-zero when something needed is missing.";

/// The oldest Rust that builds the engine and its modules: the workspace's `rust-version`.
const RUST_NEEDED: &str = env!("CARGO_PKG_RUST_VERSION");
/// The oldest CMake the C++ SDK's package and modules work with.
const CMAKE_NEEDED: &str = "3.28";
/// Visual Studio 2022 17.8 is the first with MSVC 19.38, the oldest the C++ SDK builds with.
const VISUAL_STUDIO_NEEDED: &str = "17.8";
/// Under this much free space where builds go, the doctor warns: a debug build of the engine
/// and its tests takes more.
const DISK_WANTED_GB: u64 = 60;
/// How long a tool has to say its version.
const TOOL: Duration = Duration::from_secs(30);

/// `ackee doctor ...`.
pub fn cmd_doctor(args: &[String]) -> Result<(), String> {
    let parsed = crate::parse(args, &["--json"], &["--skip", "--remote"])?;
    if let [platform] = parsed.positional.as_slice()
        && let Some(platform) = crate::doctor_apple::ApplePlatform::parse(platform)
    {
        let findings = match parsed.value("--remote") {
            Some(host) => crate::doctor_apple::findings(
                &crate::doctor_apple::RemoteMac {
                    host: host.to_owned(),
                },
                platform,
            ),
            None if cfg!(target_os = "macos") => {
                crate::doctor_apple::findings(&crate::doctor_apple::LocalMac, platform)
            }
            None => {
                return Err("this is not a Mac: name one with --remote <mac>".into());
            }
        };
        return report(DoctorReport::new(findings), parsed.has("--json"));
    }
    if parsed.value("--remote").is_some() {
        return Err(format!(
            "--remote is for `ackee doctor macos` or `ios`\n\n{USAGE}"
        ));
    }
    if !parsed.positional.is_empty() {
        return Err(format!(
            "`ackee doctor` takes `macos`, `ios` or nothing\n\n{USAGE}"
        ));
    }
    let skip: Vec<&str> = parsed
        .value("--skip")
        .map(|list| list.split(',').map(str::trim).collect())
        .unwrap_or_default();
    report(DoctorReport::new(findings(&skip)), parsed.has("--json"))
}

/// Prints a report, and fails when something needed is missing.
fn report(report: DoctorReport, json: bool) -> Result<(), String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("a report serializes")
        );
    } else {
        print(&report);
    }
    let missing = count(&report, Status::Missing);
    if missing == 0 {
        Ok(())
    } else {
        Err(format!(
            "{missing} thing{} this engine needs {} missing",
            if missing == 1 { "" } else { "s" },
            if missing == 1 { "is" } else { "are" }
        ))
    }
}

fn count(report: &DoctorReport, status: Status) -> usize {
    report
        .findings
        .iter()
        .filter(|finding| finding.status == status)
        .count()
}

fn print(report: &DoctorReport) {
    for finding in &report.findings {
        let mark = match finding.status {
            Status::Ok => "ok     ",
            Status::Warning => "warning",
            Status::Missing => "MISSING",
        };
        println!("{mark}  {:<18} {}", finding.title, finding.detail);
        if !finding.fix.is_empty() {
            println!("{:<28}fix: {}", "", finding.fix);
        }
    }
    let warnings = count(report, Status::Warning);
    println!();
    if report.ok && warnings == 0 {
        println!("everything this engine needs is here");
    } else if report.ok {
        println!("everything this engine needs is here; {warnings} optional thing(s) are not");
    } else {
        println!(
            "{} needed, {warnings} optional thing(s) missing",
            count(report, Status::Missing)
        );
    }
}

/// One check: it looks, and reports what it found.
type Check = fn() -> Vec<Finding>;

/// Every check, in the order a developer would fix them, without the ones named in `skip`.
pub fn findings(skip: &[&str]) -> Vec<Finding> {
    let mut checks: Vec<(&str, Check)> =
        vec![("rust", || vec![rust()]), ("cargo", || vec![cargo()])];
    if cfg!(windows) {
        checks.push(("msvc", || vec![msvc()]));
        checks.push(("windows_sdk", || vec![windows_sdk()]));
    } else {
        checks.push(("cc", || vec![c_compiler()]));
    }
    checks.push(("cmake", || vec![cmake()]));
    checks.push(("programs", programs));
    checks.push(("launcher", || vec![launcher()]));
    if cfg!(windows) {
        checks.push(("dxc", || vec![dxc()]));
        checks.push(("agility", || vec![agility()]));
        checks.push(("dlss", || vec![dlss()]));
    }
    checks.push(("steam", || vec![steam()]));
    checks.push(("gpu", || vec![gpu()]));
    checks.push(("disk", || vec![disk()]));
    checks
        .into_iter()
        .filter(|(id, _)| !skip.contains(id))
        .flat_map(|(_, check)| check())
        .collect()
}

fn finding(id: &str, title: &str, status: Status, detail: impl Into<String>, fix: &str) -> Finding {
    Finding {
        id: id.to_owned(),
        title: title.to_owned(),
        status,
        detail: detail.into(),
        // Nothing to fix in what is fine.
        fix: if status == Status::Ok {
            String::new()
        } else {
            fix.to_owned()
        },
    }
}

/// The program an environment variable names, or `default` on the `PATH`.
fn tool(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(default), PathBuf::from)
}

/// The word after `after` in what `program --version` prints: `1.98.1` from
/// `rustc 1.98.1 (48a229cea 2026-09-01)`, `3.31.2` from `cmake version 3.31.2`.
fn tool_version(program: &Path, after: &str) -> Option<String> {
    let captured = probe::run(program, &["--version"], TOOL).ok()?;
    if !captured.success {
        return None;
    }
    let mut words = captured.stdout.split_whitespace();
    words.by_ref().find(|word| *word == after)?;
    words.next().map(str::to_owned)
}

/// A tool that must be there and at least `needed`.
fn versioned(
    id: &str,
    title: &str,
    program: &Path,
    after: &str,
    needed: &str,
    fix: &str,
) -> Finding {
    match tool_version(program, after) {
        Some(version) if version_at_least(&version, needed) => finding(
            id,
            title,
            Status::Ok,
            format!("{version} (needs {needed} or newer)"),
            fix,
        ),
        Some(version) => finding(
            id,
            title,
            Status::Missing,
            format!("{version} is older than the {needed} this engine needs"),
            fix,
        ),
        None => finding(
            id,
            title,
            Status::Missing,
            format!("`{}` was not found", program.display()),
            fix,
        ),
    }
}

fn rust() -> Finding {
    versioned(
        "rust",
        "Rust",
        &tool("RUSTC", "rustc"),
        "rustc",
        RUST_NEEDED,
        "install Rust from https://rustup.rs, or run `rustup update stable`",
    )
}

fn cargo() -> Finding {
    let program = tool("CARGO", "cargo");
    match tool_version(&program, "cargo") {
        Some(version) => finding("cargo", "Cargo", Status::Ok, version, ""),
        None => finding(
            "cargo",
            "Cargo",
            Status::Missing,
            format!("`{}` was not found", program.display()),
            "install Rust from https://rustup.rs; Cargo comes with it",
        ),
    }
}

fn cmake() -> Finding {
    versioned(
        "cmake",
        "CMake",
        &tool("CMAKE", "cmake"),
        "version",
        CMAKE_NEEDED,
        "install CMake 3.28 or newer from https://cmake.org/download and put it on the PATH \
         (C++ projects are built with it)",
    )
}

/// Visual Studio's own locator, which every edition since 2017 installs at a fixed place.
fn vswhere() -> PathBuf {
    std::env::var_os("ACKEE_VSWHERE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let programs = std::env::var_os("ProgramFiles(x86)")
                .unwrap_or_else(|| r"C:\Program Files (x86)".into());
            PathBuf::from(programs).join(r"Microsoft Visual Studio\Installer\vswhere.exe")
        })
}

fn msvc() -> Finding {
    const FIX: &str = "install Visual Studio 2022 or its Build Tools with the \"Desktop \
                       development with C++\" workload (https://visualstudio.microsoft.com/downloads)";
    let version = probe::run(
        &vswhere(),
        &[
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationVersion",
        ],
        TOOL,
    )
    .ok()
    .filter(|captured| captured.success)
    .map(|captured| captured.stdout.trim().to_owned())
    .filter(|version| !version_numbers(version).is_empty());
    match version {
        Some(version) if version_at_least(&version, VISUAL_STUDIO_NEEDED) => finding(
            "msvc",
            "MSVC build tools",
            Status::Ok,
            format!("Visual Studio {version} with the C++ tools"),
            FIX,
        ),
        // Rust links with it at any version; it is C++ projects that need the newer one.
        Some(version) => finding(
            "msvc",
            "MSVC build tools",
            Status::Warning,
            format!(
                "Visual Studio {version}: Rust projects build, C++ projects need \
                 {VISUAL_STUDIO_NEEDED} or newer"
            ),
            "update Visual Studio 2022 from the Visual Studio Installer",
        ),
        None => finding(
            "msvc",
            "MSVC build tools",
            Status::Missing,
            "no Visual Studio with the C++ tools was found (Rust needs its linker too)",
            FIX,
        ),
    }
}

fn windows_sdk() -> Finding {
    let kits = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join(r"Windows Kits\10\Lib");
    let newest = std::fs::read_dir(&kits)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("10."))
        .max_by_key(|name| version_numbers(name));
    match newest {
        Some(version) => finding("windows_sdk", "Windows SDK", Status::Ok, version, ""),
        None => finding(
            "windows_sdk",
            "Windows SDK",
            Status::Missing,
            "no Windows 10 or 11 SDK was found",
            "add a Windows SDK in the Visual Studio Installer (it comes with the C++ workload)",
        ),
    }
}

fn c_compiler() -> Finding {
    let program = tool("CC", "cc");
    match probe::run(&program, &["--version"], TOOL) {
        Ok(captured) if captured.success => finding(
            "cc",
            "C and C++ compiler",
            Status::Ok,
            captured.stdout.lines().next().unwrap_or_default().trim(),
            "",
        ),
        _ => finding(
            "cc",
            "C and C++ compiler",
            Status::Missing,
            format!("`{}` was not found", program.display()),
            "install GCC 13 or newer, or Clang 17 or newer (Rust needs a linker, and C++ \
             projects a compiler)",
        ),
    }
}

/// The launcher: optional, since everything it does `ackee` does too, and an engine from
/// before Phase 93 has none.
fn launcher() -> Finding {
    const FIX: &str = "cargo build -p ackee_launcher";
    match paths::sibling_executable("ackee_launcher") {
        Ok(program) => match tool_version(&program, "ackee_launcher") {
            Some(version) if version == ackee_project::ENGINE_VERSION => finding(
                "launcher",
                "Launcher",
                Status::Ok,
                format!("ackee_launcher {version}"),
                FIX,
            ),
            _ => finding(
                "launcher",
                "Launcher",
                Status::Warning,
                "`ackee_launcher` is there and is not this engine's version: it was built apart",
                FIX,
            ),
        },
        Err(_) => finding(
            "launcher",
            "Launcher",
            Status::Warning,
            "`ackee_launcher` is not beside `ackee`: `ackee launcher` cannot open it",
            FIX,
        ),
    }
}

/// The player and the editor: there beside `ackee`, and the same version as it.
fn programs() -> Vec<Finding> {
    [
        ("player", "Player", "ackee_player"),
        ("editor", "Editor", "ackee_editor"),
    ]
    .into_iter()
    .map(|(id, title, name)| {
        let fix = format!(
            "cargo build -p ackee_cli -p ackee_player -p ackee_editor (it builds `{name}`)"
        );
        let Ok(program) = paths::sibling_executable(name) else {
            return finding(
                id,
                title,
                Status::Missing,
                format!("`{name}` is not beside `ackee`"),
                &fix,
            );
        };
        match tool_version(&program, name) {
            Some(version) if version == ackee_project::ENGINE_VERSION => {
                finding(id, title, Status::Ok, format!("{name} {version}"), &fix)
            }
            Some(version) => finding(
                id,
                title,
                Status::Missing,
                format!(
                    "`{name}` is version {version} and `ackee` is {}: they were built apart",
                    ackee_project::ENGINE_VERSION
                ),
                &fix,
            ),
            // A program built before it could say its version: there, and not confirmed.
            None => finding(
                id,
                title,
                Status::Warning,
                format!("`{name}` is there and did not say its version; it may be an older build"),
                &fix,
            ),
        }
    })
    .collect()
}

fn dxc() -> Finding {
    match paths::dxc_libraries() {
        Some(_) => finding(
            "dxc",
            "DXC libraries",
            Status::Ok,
            "dxcompiler.dll and dxil.dll are here",
            "",
        ),
        None => finding(
            "dxc",
            "DXC libraries",
            Status::Warning,
            "not here: on D3D12, ray-traced reflections fall back to screen space (Vulkan is \
             not affected)",
            "run scripts/fetch-dxc.ps1, which puts Microsoft's two libraries beside `ackee`",
        ),
    }
}

fn agility() -> Finding {
    match paths::agility_runtime() {
        Some(_) => finding(
            "agility",
            "Agility SDK",
            Status::Ok,
            "D3D12Core.dll is here",
            "",
        ),
        None => finding(
            "agility",
            "Agility SDK",
            Status::Warning,
            "not here: D3D12 uses the runtime Windows has, with whatever Shader Model that is",
            "run scripts/fetch-agility.ps1, which puts Microsoft's runtime in `D3D12` beside `ackee`",
        ),
    }
}

/// DLSS's files: set up beside `ackee`, or NVIDIA's SDK somewhere on this computer and the
/// command that sets it up, or neither. The computer is only searched when DLSS is not set up.
fn dlss() -> Finding {
    let installed = files::installed();
    let sdk = if installed.is_ready() {
        None
    } else {
        files::find_sdk()
    };
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    dlss_finding(&installed, sdk.as_ref(), &beside)
}

/// [`dlss`] over what was found. `beside` is the directory `ackee` is in, where the files go.
fn dlss_finding(installed: &Installed, sdk: Option<&Sdk>, beside: &Path) -> Finding {
    let report =
        |status, detail: String, fix: &str| finding("dlss", "NVIDIA DLSS", status, detail, fix);
    if installed.is_ready() {
        return report(
            Status::Ok,
            format!("set up, with {}", installed.features().join(", ")),
            "",
        );
    }
    const WITHOUT: &str = "games upscale with FSR, which every GPU runs";
    let Some(sdk) = sdk else {
        return report(
            Status::Warning,
            format!("not set up, and NVIDIA's DLSS SDK was not found on this computer: {WITHOUT}"),
            "download NVIDIA's DLSS SDK (https://github.com/NVIDIA/DLSS), set DLSS_SDK to its \
             folder and run `ackee doctor` again for the command that sets it up",
        );
    };
    let root = sdk.root.display();
    if !sdk.complete {
        return report(
            Status::Warning,
            format!("NVIDIA's DLSS SDK is at {root}, without its libraries: {WITHOUT}"),
            &format!("run `git lfs pull` in {root}, then `ackee doctor` again"),
        );
    }
    let mut steps = vec![format!("$env:DLSS_SDK = {}", quoted(&sdk.root))];
    // A shim that is there and does not load (a stub, built without the SDK) is built again.
    if installed.shim.is_err() {
        let release = beside.file_name().is_some_and(|name| name == "release");
        steps.push(format!(
            "cargo build -p ackee_ngx{}",
            if release { " --release" } else { "" }
        ));
    }
    if installed.super_resolution.is_none() {
        steps.push(format!(
            "pwsh scripts/fetch-dlss.ps1 -Destination {}",
            quoted(beside)
        ));
    }
    report(
        Status::Warning,
        format!("NVIDIA's DLSS SDK is at {root}, not set up for Ackee yet: {WITHOUT}"),
        &format!(
            "in PowerShell, in the engine's checkout: {}",
            steps.join("; ")
        ),
    )
}

/// A path as PowerShell takes it literally, whatever is in it.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

fn steam() -> Finding {
    match paths::steam_libraries() {
        Ok(_) => finding(
            "steam",
            "Steamworks",
            Status::Ok,
            "the Steam shim and Valve's library are here",
            "",
        ),
        Err(_) => finding(
            "steam",
            "Steamworks",
            Status::Warning,
            "not here: a game with a Steam app id cannot be packaged for Steam",
            "download the Steamworks SDK, set STEAMWORKS_SDK and build `ackee_steam` (see the \
             platform services chapter of the book)",
        ),
    }
}

/// The adapter the engine would draw with, asked of wgpu the way the renderer asks.
fn gpu() -> Finding {
    use ackee_engine::render::wgpu;

    const FIX: &str = "update the GPU's driver; the engine needs Vulkan 1.2 or Direct3D 12";
    let instance = ackee_engine::render::Renderer::create_instance();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }));
    let Ok(adapter) = adapter else {
        return finding(
            "gpu",
            "GPU",
            Status::Warning,
            "no hardware GPU was found: games run on a software renderer, slowly",
            FIX,
        );
    };
    let info = adapter.get_info();
    let driver = [info.driver.as_str(), info.driver_info.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let detail = format!(
        "{} on {:?}{}",
        info.name,
        info.backend,
        if driver.is_empty() {
            String::new()
        } else {
            format!(", driver {driver}")
        }
    );
    match info.device_type {
        wgpu::DeviceType::Cpu => finding(
            "gpu",
            "GPU",
            Status::Warning,
            format!("{detail}: a software renderer, so games run slowly"),
            FIX,
        ),
        _ => finding("gpu", "GPU", Status::Ok, detail, FIX),
    }
}

/// Where a build of the engine puts its output: `CARGO_TARGET_DIR`, or `target` in the
/// checkout.
fn build_dir() -> Option<PathBuf> {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| paths::engine_root().ok().map(|root| root.join("target")))
}

fn disk() -> Finding {
    const FIX: &str = "free some space, or set CARGO_TARGET_DIR to a drive with more";
    let Some(dir) = build_dir() else {
        return finding(
            "disk",
            "Disk space",
            Status::Warning,
            "the engine's checkout was not found, so nowhere to measure",
            "set ACKEE_ENGINE_ROOT to the engine's checkout",
        );
    };
    // The build folder may not exist yet; the drive it will be on does.
    let existing = dir
        .ancestors()
        .find(|path| path.exists())
        .unwrap_or(&dir)
        .to_path_buf();
    match free_bytes(&existing) {
        Some(bytes) => {
            let gb = bytes / (1 << 30);
            let detail = format!("{gb} GB free where builds go ({})", dir.display());
            if gb >= DISK_WANTED_GB {
                finding("disk", "Disk space", Status::Ok, detail, FIX)
            } else {
                finding(
                    "disk",
                    "Disk space",
                    Status::Warning,
                    format!(
                        "{detail}: a debug build of the engine and its tests can take over \
                         {DISK_WANTED_GB} GB"
                    ),
                    FIX,
                )
            }
        }
        None => finding(
            "disk",
            "Disk space",
            Status::Warning,
            format!("could not measure the free space at {}", dir.display()),
            FIX,
        ),
    }
}

/// The free space on the drive holding `path`, asked of the system's own tool: the standard
/// library has no call for it, and a tool needs no `unsafe`.
fn free_bytes(path: &Path) -> Option<u64> {
    if cfg!(windows) {
        let root: PathBuf = path.components().take(2).collect();
        let captured = probe::run(
            Path::new("fsutil"),
            &["volume", "diskfree", &root.to_string_lossy()],
            TOOL,
        )
        .ok()?;
        fsutil_free(&captured.stdout)
    } else {
        let captured = probe::run(Path::new("df"), &["-Pk", &path.to_string_lossy()], TOOL).ok()?;
        df_free(&captured.stdout)
    }
}

/// The first number `fsutil volume diskfree` prints: the free bytes, with whatever the
/// system's language uses to group digits.
fn fsutil_free(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.contains(':'))?;
    let number = line.split_once(':')?.1.split('(').next()?;
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The fourth column of `df -Pk`'s second line: free kilobytes.
pub(crate) fn df_free(text: &str) -> Option<u64> {
    let kilobytes: u64 = text
        .lines()
        .nth(1)?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()?;
    Some(kilobytes * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_read_from_the_systems_tools() {
        let fsutil = "Total free bytes                :   164,480,892,928 (153.2 GB)\r\n\
                      Total bytes                     : 2,000,381,014,016 (  1.8 TB)\r\n\
                      Total quota free bytes          :   164,480,892,928 (153.2 GB)\r\n";
        assert_eq!(fsutil_free(fsutil), Some(164_480_892_928));
        // Another language groups digits another way.
        assert_eq!(
            fsutil_free("Freie Bytes insgesamt : 164.480.892.928 (153,2 GB)\r\n"),
            Some(164_480_892_928)
        );
        assert_eq!(fsutil_free("Error:  Access is denied."), None);
        assert_eq!(fsutil_free(""), None);

        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                  /dev/sda1 100000000 40000000 60000000 40% /\n";
        assert_eq!(df_free(df), Some(60_000_000 * 1024));
        assert_eq!(df_free("Filesystem\n"), None);
    }

    /// What the doctor says of DLSS follows what is on the machine, down to a command with the
    /// SDK's own path in it and only the steps that are left.
    #[test]
    fn dlss_is_reported_by_what_was_found() {
        let shim = || Ok(PathBuf::from("ackee_ngx.dll"));
        let installed = |shim, super_resolution: Option<&str>| Installed {
            shim,
            super_resolution: super_resolution.map(PathBuf::from),
            ray_reconstruction: None,
            frame_generation: None,
        };
        let absent = || Err(ackee_upscale::UpscaleError::Unavailable("none".into()));
        let sdk = |complete| Sdk {
            root: PathBuf::from("D:/Ada's SDKs/dlss"),
            complete,
        };
        let debug = Path::new("target/debug");

        let ready = dlss_finding(&installed(shim(), Some("nvngx_dlss.dll")), None, debug);
        assert_eq!(ready.status, Status::Ok);
        assert!(ready.detail.contains("Super Resolution"), "{ready:?}");

        let nothing = dlss_finding(&installed(absent(), None), None, debug);
        assert_eq!(nothing.status, Status::Warning);
        assert!(nothing.detail.contains("not found"), "{nothing:?}");
        assert!(
            nothing.fix.contains("github.com/NVIDIA/DLSS"),
            "{nothing:?}"
        );

        let found = dlss_finding(&installed(absent(), None), Some(&sdk(true)), debug);
        assert_eq!(found.status, Status::Warning);
        assert!(found.detail.contains("D:/Ada's SDKs/dlss"), "{found:?}");
        assert!(
            found.fix.ends_with(
                "$env:DLSS_SDK = 'D:/Ada''s SDKs/dlss'; cargo build -p ackee_ngx; \
                 pwsh scripts/fetch-dlss.ps1 -Destination 'target/debug'"
            ),
            "{found:?}"
        );

        let release = Path::new("target/release");
        let half = dlss_finding(
            &installed(absent(), Some("nvngx_dlss.dll")),
            Some(&sdk(true)),
            release,
        );
        assert!(half.fix.ends_with("ackee_ngx --release"), "{half:?}");
        let half = dlss_finding(&installed(shim(), None), Some(&sdk(true)), debug);
        assert!(!half.fix.contains("cargo build"), "{half:?}");
        assert!(half.fix.contains("fetch-dlss.ps1"), "{half:?}");

        let pointers = dlss_finding(&installed(absent(), None), Some(&sdk(false)), debug);
        assert!(pointers.fix.contains("git lfs pull"), "{pointers:?}");
    }

    #[test]
    fn a_finding_that_is_fine_has_nothing_to_fix() {
        let fine = finding("rust", "Rust", Status::Ok, "1.98.1", "install Rust");
        assert!(fine.fix.is_empty());
        let absent = finding("rust", "Rust", Status::Missing, "not found", "install Rust");
        assert_eq!(absent.fix, "install Rust");
    }

    #[test]
    fn skipped_checks_are_left_out_and_the_rest_keep_their_order() {
        let all: Vec<String> = findings(&["gpu", "disk", "programs"])
            .into_iter()
            .map(|finding| finding.id)
            .collect();
        assert_eq!(all[0], "rust");
        assert_eq!(all[1], "cargo");
        assert!(all.contains(&"cmake".to_owned()));
        assert!(!all.contains(&"gpu".to_owned()) && !all.contains(&"player".to_owned()));
        if cfg!(windows) {
            assert!(all.contains(&"msvc".to_owned()) && all.contains(&"dxc".to_owned()));
        }
    }
}

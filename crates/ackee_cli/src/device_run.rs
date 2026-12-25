//! `ackee devices` and `ackee run --device` (Phase 100A8): a development build of the game on
//! an iPhone, an iPad or the Simulator, through the Mac it is connected to.
//!
//! The devices come from Apple's own tools: `xcrun devicectl` for phones and tablets on a cable
//! or the network, `xcrun simctl` for simulators. A run packages the game for the device's SDK
//! (the same project `ackee package --target ios` writes), builds it with `xcodebuild`, installs
//! it, launches it with its console attached and streams the game's log back until the game
//! ends or the run is stopped.
//!
//! Signing stays Xcode's: a build for a device is signed automatically for the team given with
//! `--team`, `[ios] team` or `ACKEE_IOS_TEAM`, with the Apple account already signed in to Xcode.
//! Ackee never reads a certificate or a provisioning profile.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ackee_engine::device_link;
use ackee_project::Project;
use serde::Serialize;

use crate::static_player::IosSdk;

/// What the engine logs once the game has drawn its first frame (see the runner).
pub const FIRST_FRAME: &str = "the first frame is drawn";

/// Whether a line of the game's console says it crashed. `simctl` ends with success whatever
/// became of the game, so the run reads the game's own words.
pub fn is_crash(line: &str) -> bool {
    line.contains("panicked at") || line.starts_with("fatal runtime error")
}

/// The environment variable a team id may come from, for a machine that builds for one team.
pub const TEAM_ENV: &str = "ACKEE_IOS_TEAM";

/// Whether a device is real hardware or a simulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Device,
    Simulator,
}

/// An iPhone, an iPad or a simulator of one that a build can be run on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppleDevice {
    /// The name its owner gave it, or the simulator's name.
    pub name: String,
    pub udid: String,
    pub kind: Kind,
    /// What it is: "iPhone 14", "iPad Pro 13-inch (M4)".
    pub model: String,
    /// "iOS 27.2.1".
    pub os: String,
    /// Whether a build can go on it now: a paired device that is connected, or a booted
    /// simulator. A simulator that is shut down is booted for a run that names it.
    pub ready: bool,
    /// Its state in words, for the list.
    pub state: String,
}

impl AppleDevice {
    pub fn sdk(&self) -> IosSdk {
        match self.kind {
            Kind::Device => IosSdk::Device,
            Kind::Simulator => IosSdk::Simulator,
        }
    }

    /// The device in a line: "iPhone (3), an iPhone 14 on iOS 27.2.1".
    pub fn describe(&self) -> String {
        let what = match self.kind {
            Kind::Device => &self.model,
            Kind::Simulator => &format!("{} simulator", self.model),
        };
        let article = match what.chars().next() {
            Some('i' | 'a' | 'e' | 'o' | 'u' | 'A' | 'E' | 'I' | 'O' | 'U') => "an",
            _ => "a",
        };
        if self.name == self.model {
            format!("{article} {what} on {}", self.os)
        } else {
            format!("{}, {article} {what} on {}", self.name, self.os)
        }
    }
}

/// The phones and tablets in `xcrun devicectl list devices --json-output`. Simulators show up
/// there too, while booted; they are left to [`parse_simctl`], which lists them all.
pub fn parse_devicectl(json: &str) -> Result<Vec<AppleDevice>, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("devicectl's device list: {e}"))?;
    let Some(devices) = root
        .pointer("/result/devices")
        .and_then(serde_json::Value::as_array)
    else {
        return Err("devicectl's device list has no `result.devices`".into());
    };
    let text = |device: &serde_json::Value, path: &str| -> String {
        device
            .pointer(path)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let mut found = Vec::new();
    for device in devices {
        if text(device, "/hardwareProperties/reality") != "physical" {
            continue;
        }
        // Builds here are for iPhone and iPad; a watch, a TV or a Vision Pro is not one.
        let platform = text(device, "/hardwareProperties/platform");
        if platform != "iOS" && platform != "iPadOS" {
            continue;
        }
        let udid = match text(device, "/hardwareProperties/udid") {
            udid if udid.is_empty() => text(device, "/identifier"),
            udid => udid,
        };
        let paired = text(device, "/connectionProperties/pairingState") == "paired";
        let transport = text(device, "/connectionProperties/transportType");
        let developer_mode = text(device, "/deviceProperties/developerModeStatus");
        let (ready, state) = if !paired {
            (false, "not paired with this Mac".to_owned())
        } else if transport.is_empty() {
            (false, "not connected".to_owned())
        } else if developer_mode == "disabled" {
            (false, "Developer Mode is off".to_owned())
        } else {
            let how = match transport.as_str() {
                "wired" => "by cable",
                "localNetwork" => "over the network",
                other => other,
            };
            (true, format!("connected {how}"))
        };
        let model = match text(device, "/hardwareProperties/marketingName") {
            model if model.is_empty() => text(device, "/hardwareProperties/deviceType"),
            model => model,
        };
        let version = text(device, "/deviceProperties/osVersionNumber");
        found.push(AppleDevice {
            name: text(device, "/deviceProperties/name"),
            udid,
            kind: Kind::Device,
            model,
            os: format!("{platform} {version}").trim().to_owned(),
            ready,
            state,
        });
    }
    Ok(found)
}

/// The iPhone and iPad simulators in `xcrun simctl list devices available -j`.
pub fn parse_simctl(json: &str) -> Result<Vec<AppleDevice>, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("simctl's device list: {e}"))?;
    let Some(runtimes) = root.get("devices").and_then(serde_json::Value::as_object) else {
        return Err("simctl's device list has no `devices`".into());
    };
    let mut found = Vec::new();
    for (runtime, devices) in runtimes {
        // "com.apple.CoreSimulator.SimRuntime.iOS-27-2" is iOS 27.2; tvOS, watchOS and
        // visionOS runtimes are not for these builds.
        let Some(version) = runtime
            .rsplit('.')
            .next()
            .and_then(|v| v.strip_prefix("iOS-"))
        else {
            continue;
        };
        let os = format!("iOS {}", version.replace('-', "."));
        for device in devices.as_array().into_iter().flatten() {
            let text = |key: &str| -> String {
                device
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            if device
                .get("isAvailable")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
            {
                continue;
            }
            // "com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro" is an iPhone 18 Pro.
            let model = text("deviceTypeIdentifier")
                .rsplit('.')
                .next()
                .map(|kind| kind.replace('-', " "))
                .filter(|kind| !kind.is_empty())
                .unwrap_or_else(|| text("name"));
            let state = text("state");
            found.push(AppleDevice {
                name: text("name"),
                udid: text("udid"),
                kind: Kind::Simulator,
                model,
                os: os.clone(),
                ready: state == "Booted",
                state: match state.as_str() {
                    "Booted" => "booted".to_owned(),
                    "Shutdown" => "shut down".to_owned(),
                    other => other.to_lowercase(),
                },
            });
        }
    }
    Ok(found)
}

/// Every device a run could go to, devices before simulators and the ready ones first. A Mac
/// whose Xcode has no `devicectl` still lists its simulators; why the devices are missing comes
/// back as the second value.
pub fn list() -> Result<(Vec<AppleDevice>, Option<String>), String> {
    if !cfg!(target_os = "macos") {
        return Err("iPhones, iPads and the Simulator are reached through a Mac with Xcode".into());
    }
    let mut devices = Vec::new();
    let mut trouble = None;
    match devicectl_devices() {
        Ok(found) => devices.extend(found),
        Err(why) => trouble = Some(why),
    }
    let output = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .map_err(|e| format!("cannot run `xcrun simctl`: {e} (is Xcode installed?)"))?;
    if !output.status.success() {
        return Err(format!(
            "`xcrun simctl list` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    devices.extend(parse_simctl(&String::from_utf8_lossy(&output.stdout))?);
    devices.sort_by_key(|device| (device.kind == Kind::Simulator, !device.ready));
    Ok((devices, trouble))
}

/// `devicectl` writes its JSON to a file, not to stdout.
fn devicectl_devices() -> Result<Vec<AppleDevice>, String> {
    let file = std::env::temp_dir().join(format!("ackee-devices-{}.json", std::process::id()));
    let output = Command::new("xcrun")
        .args(["devicectl", "list", "devices", "--quiet", "--json-output"])
        .arg(&file)
        .output()
        .map_err(|e| format!("cannot run `xcrun devicectl`: {e}"))?;
    let json = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    if !output.status.success() {
        return Err(format!(
            "`xcrun devicectl list devices` failed (it comes with Xcode 15 and later): {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_devicectl(&json.map_err(|e| format!("devicectl wrote no device list: {e}"))?)
}

/// The device a run goes to. Named, it is the one whose UDID or name that is. Otherwise it is
/// the one connected iPhone or iPad, or else the one booted simulator; more than one, or none,
/// is for the user to settle.
pub fn pick<'a>(
    devices: &'a [AppleDevice],
    wanted: Option<&str>,
) -> Result<&'a AppleDevice, String> {
    let listing = || {
        let lines: Vec<String> = devices
            .iter()
            .map(|d| format!("  {}  {} ({})", d.udid, d.name, d.state))
            .collect();
        match lines.is_empty() {
            true => "no iPhone, iPad or simulator was found".to_owned(),
            false => format!("the devices:\n{}", lines.join("\n")),
        }
    };
    if let Some(wanted) = wanted {
        if let Some(device) = devices.iter().find(|d| d.udid.eq_ignore_ascii_case(wanted)) {
            return Ok(device);
        }
        let named: Vec<&AppleDevice> = devices
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(wanted))
            .collect();
        return match named.as_slice() {
            [device] => Ok(device),
            [] => Err(format!("no device is called `{wanted}`; {}", listing())),
            _ => Err(format!(
                "more than one device is called `{wanted}`: name it by its UDID; {}",
                listing()
            )),
        };
    }
    for kind in [Kind::Device, Kind::Simulator] {
        let ready: Vec<&AppleDevice> = devices
            .iter()
            .filter(|d| d.kind == kind && d.ready)
            .collect();
        match ready.as_slice() {
            [] => continue,
            [device] => return Ok(device),
            _ => {
                return Err(format!(
                    "more than one {} is ready; name one with --device=<name or UDID>; {}",
                    match kind {
                        Kind::Device => "iPhone or iPad",
                        Kind::Simulator => "simulator",
                    },
                    listing()
                ));
            }
        }
    }
    Err(format!(
        "no iPhone or iPad is connected and no simulator is booted: connect one (unlocked, \
         with Developer Mode on), or name a simulator with --device=<name>; {}",
        listing()
    ))
}

/// The team a device build is signed for: `--team`, then `[ios] team`, then `ACKEE_IOS_TEAM`.
pub fn team(flag: Option<&str>, manifest: Option<&str>, env: Option<&str>) -> Option<String> {
    [flag, manifest, env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|team| !team.is_empty())
        .map(str::to_owned)
}

/// A bundle id for a development build of a game that still has the `com.example.` one: an app
/// id is unique across every team, so the team is part of it.
pub fn development_bundle_id(project: &str, team: &str) -> String {
    let name: String = project
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c.to_ascii_lowercase(),
            false => '-',
        })
        .collect();
    format!(
        "dev.ackee.{}.{}",
        name.trim_matches('-'),
        team.to_ascii_lowercase()
    )
}

/// `xcodebuild`'s arguments for the project `ackee package` wrote, building into `out`'s
/// `build` folder. A build for a device (`udid`) names it as the destination, so that Xcode, with
/// the Apple account signed in to it, registers a device the team does not have yet and makes a
/// profile that includes it, as its own Run does; that takes the target's scheme, which Xcode
/// makes for it.
pub fn xcodebuild_args(
    project_file: &Path,
    target: &str,
    sdk: IosSdk,
    out: &Path,
    udid: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["-project".into(), project_file.display().to_string()];
    match (sdk, udid) {
        (IosSdk::Device, Some(udid)) => args.extend([
            "-scheme".into(),
            target.into(),
            "-sdk".into(),
            sdk.xcode_name().into(),
            "-configuration".into(),
            "Release".into(),
            "-destination".into(),
            format!("id={udid}"),
        ]),
        _ => args.extend([
            "-target".into(),
            target.into(),
            "-sdk".into(),
            sdk.xcode_name().into(),
            "-configuration".into(),
            "Release".into(),
        ]),
    }
    if sdk == IosSdk::Device {
        args.push("-allowProvisioningUpdates".into());
        if udid.is_some() {
            args.push("-allowProvisioningDeviceRegistration".into());
        }
    }
    args.push(format!("SYMROOT={}", out.join("build").display()));
    args
}

/// Where `xcodebuild` puts the app.
pub fn built_app(out: &Path, name: &str, sdk: IosSdk) -> PathBuf {
    out.join("build")
        .join(format!("Release-{}", sdk.xcode_name()))
        .join(format!("{name}.app"))
}

/// `xcrun`'s arguments to install `app` on `device`.
pub fn install_args(device: &AppleDevice, app: &Path) -> Vec<String> {
    let app = app.display().to_string();
    match device.kind {
        Kind::Simulator => vec!["simctl".into(), "install".into(), device.udid.clone(), app],
        Kind::Device => vec![
            "devicectl".into(),
            "device".into(),
            "install".into(),
            "app".into(),
            "--device".into(),
            device.udid.clone(),
            app,
        ],
    }
}

/// `xcrun`'s arguments to launch the game with its console attached, and the environment
/// `xcrun` needs for the game's: `simctl` hands the game every `SIMCTL_CHILD_` variable;
/// `devicectl` takes them as JSON.
pub fn launch_args(
    device: &AppleDevice,
    bundle_id: &str,
    game_args: &[String],
    game_env: &[(String, String)],
) -> (Vec<String>, Vec<(String, String)>) {
    match device.kind {
        Kind::Simulator => {
            let mut args: Vec<String> = vec![
                "simctl".into(),
                "launch".into(),
                "--console".into(),
                "--terminate-running-process".into(),
                device.udid.clone(),
                bundle_id.into(),
            ];
            args.extend(game_args.iter().cloned());
            let env = game_env
                .iter()
                .map(|(key, value)| (format!("SIMCTL_CHILD_{key}"), value.clone()))
                .collect();
            (args, env)
        }
        Kind::Device => {
            let mut args: Vec<String> = vec![
                "devicectl".into(),
                "device".into(),
                "process".into(),
                "launch".into(),
                "--device".into(),
                device.udid.clone(),
                "--terminate-existing".into(),
                "--console".into(),
            ];
            if !game_env.is_empty() {
                let env: serde_json::Map<String, serde_json::Value> = game_env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone().into()))
                    .collect();
                args.push("--environment-variables".into());
                args.push(serde_json::Value::Object(env).to_string());
            }
            args.push(bundle_id.into());
            // The game's own arguments, after `--` so devicectl takes none of them for its own.
            if !game_args.is_empty() {
                args.push("--".into());
                args.extend(game_args.iter().cloned());
            }
            (args, Vec::new())
        }
    }
}

/// Whether `xcrun devicectl device info lockState --json-output` says the device is locked.
pub fn passcode_required(json: &str) -> Option<bool> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    root.pointer("/result/passcodeRequired")?.as_bool()
}

/// Waits for a locked device to be unlocked. A game launched on a locked phone starts in the
/// background, where iOS gives it ten seconds to draw before it ends it, which is less than
/// building the renderer takes on the Full tier. Where the state cannot be read, the run goes on.
fn wait_for_unlock(device: &AppleDevice) -> Result<(), String> {
    let file = std::env::temp_dir().join(format!("ackee-lock-{}.json", std::process::id()));
    let locked = || -> Option<bool> {
        let status = Command::new("xcrun")
            .args([
                "devicectl",
                "device",
                "info",
                "lockState",
                "--quiet",
                "--device",
            ])
            .arg(&device.udid)
            .arg("--json-output")
            .arg(&file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        let json = std::fs::read_to_string(&file).ok();
        let _ = std::fs::remove_file(&file);
        status.success().then_some(())?;
        passcode_required(&json?)
    };
    if locked() != Some(true) {
        return Ok(());
    }
    println!("ackee: unlock {} to start the game", device.name);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if locked() != Some(true) {
            return Ok(());
        }
    }
    Err(format!(
        "{} stayed locked: unlock it and run again",
        device.name
    ))
}

/// What `ackee run --device` was asked for.
pub struct RunOptions {
    /// `--device=<name or UDID>`; `None` for `--device` alone.
    pub device: Option<String>,
    pub team: Option<String>,
    /// Arguments for the game: `--frames N`, and whatever follows `--`.
    pub game_args: Vec<String>,
    /// `--pull <file>`: files the game wrote, relative to its working directory (the app's
    /// `Documents`), copied back once it ends.
    pub pull: Vec<String>,
    /// `--push <file>`: files put in the game's `Documents` before it starts, under their own
    /// names: a replay it is to play.
    pub push: Vec<PathBuf>,
    /// `--live` (Phase 100A21): files saved while it runs are sent to the game.
    pub live: bool,
}

/// The engine's switches a run on a device hands the game when they are set here: its log,
/// its tier, graphics and pipeline, a stand-in heat, the display link and a GPU capture.
pub const FORWARDED_ENV: [&str; 9] = [
    "ACKEE_LOG",
    "ACKEE_RENDER_TIER",
    "ACKEE_GRAPHICS",
    "ACKEE_RENDER_PIPELINE",
    "ACKEE_THERMAL_STATE",
    "ACKEE_DISPLAY_LINK",
    "ACKEE_GPU_CAPTURE",
    "ACKEE_GPU_CAPTURE_FRAME",
    "MTL_CAPTURE_ENABLED",
];

/// `xcrun`'s arguments to copy `file` into the game's `Documents` on a device.
pub fn push_args(device: &AppleDevice, bundle_id: &str, file: &Path) -> Vec<String> {
    let name = file
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    vec![
        "devicectl".into(),
        "device".into(),
        "copy".into(),
        "to".into(),
        "--device".into(),
        device.udid.clone(),
        "--domain-type".into(),
        "appDataContainer".into(),
        "--domain-identifier".into(),
        bundle_id.into(),
        "--source".into(),
        file.display().to_string(),
        "--destination".into(),
        format!("Documents/{name}"),
    ]
}

/// The simulator's data container of `bundle_id`.
fn simulator_container(device: &AppleDevice, bundle_id: &str) -> Result<PathBuf, String> {
    let output = std::process::Command::new("xcrun")
        .args([
            "simctl",
            "get_app_container",
            &device.udid,
            bundle_id,
            "data",
        ])
        .output()
        .map_err(|e| format!("cannot run xcrun: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "the simulator has no container for {bundle_id}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim(),
    ))
}

/// Puts each of `files` in the game's `Documents`.
fn push(device: &AppleDevice, bundle_id: &str, files: &[PathBuf]) -> Result<(), String> {
    for file in files {
        if !file.is_file() {
            return Err(format!("`{}` is not a file to push", file.display()));
        }
        match device.kind {
            Kind::Device => xcrun(
                &push_args(device, bundle_id, file),
                &format!("copy `{}` to the device", file.display()),
            )?,
            Kind::Simulator => {
                let documents = simulator_container(device, bundle_id)?.join("Documents");
                std::fs::create_dir_all(&documents)
                    .map_err(|e| format!("cannot create `{}`: {e}", documents.display()))?;
                let name = file.file_name().unwrap_or_default();
                std::fs::copy(file, documents.join(name))
                    .map_err(|e| format!("cannot copy `{}`: {e}", file.display()))?;
            }
        }
        println!("ackee: pushed {}", file.display());
    }
    Ok(())
}

/// `xcrun`'s arguments to copy `file`, relative to the game's working directory (its app
/// container's `Documents`), from a device to `to`. A simulator's container is a folder on this
/// Mac, which [`pull`] copies itself.
pub fn pull_args(device: &AppleDevice, bundle_id: &str, file: &str, to: &Path) -> Vec<String> {
    vec![
        "devicectl".into(),
        "device".into(),
        "copy".into(),
        "from".into(),
        "--device".into(),
        device.udid.clone(),
        "--domain-type".into(),
        "appDataContainer".into(),
        "--domain-identifier".into(),
        bundle_id.into(),
        "--source".into(),
        format!("Documents/{}", file.trim_start_matches('/')),
        "--destination".into(),
        to.display().to_string(),
    ]
}

/// Where a pulled file lands: `pulled/<file>` beside the Xcode project, keeping its folders.
pub fn pulled_path(out: &Path, file: &str) -> PathBuf {
    let mut path = out.join("pulled");
    for part in file
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != "..")
    {
        path.push(part);
    }
    path
}

/// Copies each of `files` the game wrote back to this Mac, and says where each went.
fn pull(device: &AppleDevice, bundle_id: &str, files: &[String], out: &Path) -> Result<(), String> {
    for file in files {
        let to = pulled_path(out, file);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        match device.kind {
            Kind::Device => xcrun(
                &pull_args(device, bundle_id, file, &to),
                &format!("copy `{file}` back"),
            )?,
            Kind::Simulator => {
                let container = simulator_container(device, bundle_id)?;
                let from = container
                    .join("Documents")
                    .join(file.trim_start_matches('/'));
                std::fs::copy(&from, &to)
                    .map_err(|e| format!("cannot copy `{}` back: {e}", from.display()))?;
            }
        }
        println!("ackee: pulled {file} to {}", to.display());
    }
    Ok(())
}

/// `ackee run --device`: package, build, install, launch and stream the log.
pub fn run(project: &Project, options: &RunOptions) -> Result<(), String> {
    if project.manifest.project.language == ackee_project::Language::Graph {
        return Err(
            "a graph game has no module to link into an iOS build yet; iOS loads no libraries \
             at run time"
                .into(),
        );
    }
    let (devices, trouble) = list()?;
    let device = match pick(&devices, options.device.as_deref()) {
        Ok(device) => device.clone(),
        Err(why) => {
            return Err(match trouble {
                Some(trouble) => {
                    format!("{why}\n(phones and tablets could not be listed: {trouble})")
                }
                None => why,
            });
        }
    };
    if device.kind == Kind::Device && !device.ready {
        return Err(format!("{} is {}", device.name, device.state));
    }
    println!("ackee: running on {} ({})", device.describe(), device.udid);

    let sdk = device.sdk();
    let mut app = crate::ios_project::IosApp::of(project)?;
    if sdk == IosSdk::Device {
        let env = std::env::var(TEAM_ENV).ok();
        let Some(team) = team(
            options.team.as_deref(),
            project.manifest.ios.team.as_deref(),
            env.as_deref(),
        ) else {
            return Err(format!(
                "a build for a device is signed for an Apple developer team: pass --team <id>, \
                 set `[ios] team` in ackee.toml, or set {TEAM_ENV} (the id is on \
                 developer.apple.com under Membership, or in Xcode's Accounts settings)"
            ));
        };
        if app.has_placeholder_id() {
            app.bundle_id = development_bundle_id(&app.name, &team);
            println!(
                "ackee: the game has no bundle id of its own; this build is {}",
                app.bundle_id
            );
        }
        app.team = Some(team);
    }
    let name = project.manifest.project.name.clone();
    let out = crate::package::default_dist(project).join(format!("{name}-ios"));
    // From before the build, so a file saved during it is sent.
    let live = options.live.then(|| LiveLink::new(project)).transpose()?;
    let build_id = crate::steampipe::new_build_id(project);
    println!("ackee: packaging for {}", sdk.rust_target());
    crate::write_ios_package(project, app.clone(), sdk, &out, &build_id)?;

    println!("ackee: building with Xcode");
    let project_file = out.join(format!("{name}.xcodeproj"));
    let udid = (device.kind == Kind::Device).then_some(device.udid.as_str());
    xcodebuild(&project_file, &name, sdk, &out, udid)?;
    let built = built_app(&out, &name, sdk);

    match device.kind {
        Kind::Simulator => show_simulator(&device)?,
        // A locked phone neither takes the install nor shows the game.
        Kind::Device => wait_for_unlock(&device)?,
    }
    println!("ackee: installing {}", built.display());
    xcrun(&install_args(&device, &built), "install the game")?;

    // Installing takes a while, and the phone may have locked again since.
    if device.kind == Kind::Device {
        wait_for_unlock(&device)?;
    }
    push(&device, &app.bundle_id, &options.push)?;
    println!("ackee: launching {}; its log follows", app.bundle_id);
    let mut game_env: Vec<(String, String)> = FORWARDED_ENV
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?)))
        .collect();
    let mut game_args = options.game_args.clone();
    if let Some(live) = &live {
        game_args.extend(live.game_args());
        game_env.push((device_link::TOKEN_ENV.to_owned(), live.token.clone()));
    }
    let (args, env) = launch_args(&device, &app.bundle_id, &game_args, &game_env);
    let ran = match live {
        Some(live) => live.during(&device, || stream(&args, &env)),
        None => stream(&args, &env),
    };
    // What the game wrote comes back whether or not it ended well: a crash's trace is the one
    // most worth reading.
    let pulled = pull(&device, &app.bundle_id, &options.pull, &out);
    ran.and(pulled)
}

/// The live link of a run (Phase 100A21): the project's files, and how the game is reached.
struct LiveLink {
    files: device_link::FileSync,
    project: PathBuf,
    token: String,
}

impl LiveLink {
    fn new(project: &Project) -> Result<Self, String> {
        let content = device_link::SyncRoot {
            directory: crate::package::game_files(project)?.root,
            graph: None,
        };
        let graphs = project
            .graph_modules()
            .into_iter()
            .map(|(name, directory)| device_link::SyncRoot {
                directory,
                graph: Some(name),
            });
        Ok(Self {
            files: device_link::FileSync::new(std::iter::once(content).chain(graphs).collect()),
            project: project.dir.clone(),
            token: device_link::fresh_token(),
        })
    }

    fn game_args(&self) -> [String; 2] {
        ["--live-link".into(), device_link::DEFAULT_PORT.to_string()]
    }

    /// Keeps the game's files in step while `run` runs it.
    fn during<T>(self, device: &AppleDevice, run: impl FnOnce() -> T) -> T {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let Self {
            files,
            project,
            token,
        } = self;
        let endpoint = || {
            let host = match device.kind {
                Kind::Simulator => "127.0.0.1".to_owned(),
                Kind::Device => tunnel_address(&device_details(device)?)?,
            };
            let endpoint = device_link::Endpoint {
                device: device.name.clone(),
                host,
                port: device_link::DEFAULT_PORT,
                token: token.clone(),
            };
            if let Err(error) = endpoint.write(&project) {
                eprintln!("ackee: {error}");
            }
            Some(endpoint)
        };
        let ran = std::thread::scope(|scope| {
            scope.spawn(|| files.run(endpoint, &stop, |line| println!("ackee: {line}")));
            let ran = run();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            ran
        });
        device_link::Endpoint::remove(&project);
        ran
    }
}

/// What `devicectl` says of a device.
fn device_details(device: &AppleDevice) -> Option<String> {
    let file = std::env::temp_dir().join(format!("ackee_device_{}.json", std::process::id()));
    let status = Command::new("xcrun")
        .args(["devicectl", "device", "info", "details", "--device"])
        .arg(&device.udid)
        .arg("--json-output")
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let text = std::fs::read_to_string(&file).ok();
    let _ = std::fs::remove_file(&file);
    text.filter(|_| status.is_ok_and(|status| status.success()))
}

/// The address a device has in the tunnel Xcode's tools keep to it, by cable or over the
/// network.
pub fn tunnel_address(json: &str) -> Option<String> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let address = root.pointer("/result/connectionProperties/tunnelIPAddress")?;
    Some(address.as_str()?.to_owned()).filter(|address| !address.is_empty())
}

/// Builds the app, with Xcode's long output in a log file and only its errors on screen.
fn xcodebuild(
    project_file: &Path,
    target: &str,
    sdk: IosSdk,
    out: &Path,
    udid: Option<&str>,
) -> Result<(), String> {
    let log_path = out
        .join("build")
        .join(format!("xcodebuild-{}.log", sdk.xcode_name()));
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
    }
    let log = std::fs::File::create(&log_path)
        .map_err(|e| format!("cannot write `{}`: {e}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("cannot write `{}`: {e}", log_path.display()))?;
    let status = Command::new("xcodebuild")
        .args(xcodebuild_args(project_file, target, sdk, out, udid))
        .current_dir(out)
        .stdout(log)
        .stderr(log_err)
        .status()
        .map_err(|e| format!("cannot run `xcodebuild`: {e} (is Xcode installed?)"))?;
    if status.success() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&log_path).unwrap_or_default();
    let errors: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("error:"))
        .take(20)
        .collect();
    Err(format!(
        "Xcode could not build the game{}\nits whole log is {}",
        match errors.is_empty() {
            true => String::new(),
            false => format!(":\n{}", errors.join("\n")),
        },
        log_path.display()
    ))
}

/// Boots the simulator if it is shut down, and brings the Simulator app up to show it.
fn show_simulator(device: &AppleDevice) -> Result<(), String> {
    if !device.ready {
        println!("ackee: booting {}", device.name);
        xcrun(
            &["simctl".into(), "boot".into(), device.udid.clone()],
            "boot the simulator",
        )?;
    }
    // Only the window: the run goes on without it where the app is not installed (the
    // simulators run without it, and an editor may show them in a panel of its own).
    let _ = Command::new("open")
        .args([
            "-b",
            "com.apple.iphonesimulator",
            "--args",
            "-CurrentDeviceUDID",
        ])
        .arg(&device.udid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

fn xcrun(args: &[String], what: &str) -> Result<(), String> {
    let output = Command::new("xcrun")
        .args(args)
        .output()
        .map_err(|e| format!("cannot run `xcrun`: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut why = format!("could not {what}: {}", stderr.trim());
    // A locked or sleeping phone cannot take a build; devicectl buries that in its error.
    let said = |word: &str| stderr.contains(word) || stdout.contains(word);
    if args[0] == "devicectl" && (said("locked") || said("disconnected")) {
        why.push_str("\n(unlock the device, keep it awake and run again)");
    }
    Err(why)
}

/// Runs the launch with the game's console attached and passes every line of it through,
/// saying when the first frame is up. Returns when the game ends or the run is stopped.
fn stream(args: &[String], env: &[(String, String)]) -> Result<(), String> {
    let mut child = Command::new("xcrun")
        .args(args)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run `xcrun`: {e}"))?;
    let stderr = child.stderr.take();
    let errors = std::thread::spawn(move || {
        let (mut first_frame, mut crashed) = (false, false);
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                eprintln!("{line}");
                first_frame |= line.contains(FIRST_FRAME);
                crashed |= is_crash(&line);
            }
        }
        (first_frame, crashed)
    });
    let (mut first_frame, mut crashed, mut locked) = (false, false, false);
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            println!("{line}");
            crashed |= is_crash(&line);
            locked |= line.contains("could not be, unlocked");
            if !first_frame && line.contains(FIRST_FRAME) {
                first_frame = true;
                println!("ackee: the game is up: its first frame is drawn");
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| format!("the launch did not finish: {e}"))?;
    let (first_frame_seen, crash_seen) = errors.join().unwrap_or((false, false));
    let first_frame = first_frame || first_frame_seen;
    if crashed || crash_seen {
        return Err("the game crashed; its log above says where".into());
    }
    if locked {
        return Err("the device locked before the game could open: unlock it and run again".into());
    }
    match (status.success(), first_frame) {
        (true, _) => Ok(()),
        (false, true) => Err(format!("the game ended with {status}")),
        (false, false) => Err(format!(
            "the game ended before its first frame ({status}); a device keeps the reason in its \
             crash logs (Xcode's Devices window shows them)"
        )),
    }
}

/// `ackee devices [--json]`.
pub fn cmd_devices(json: bool) -> Result<(), String> {
    let (devices, trouble) = list()?;
    if json {
        let text = serde_json::to_string_pretty(&devices).map_err(|e| e.to_string())?;
        println!("{text}");
    } else if devices.is_empty() {
        println!("no iPhone, iPad or simulator was found");
    } else {
        for device in &devices {
            println!(
                "{:<40}  {:<9}  {:<26}  {:<12}  {}",
                device.udid,
                match device.kind {
                    Kind::Device => "device",
                    Kind::Simulator => "simulator",
                },
                device.name,
                device.os,
                device.state
            );
        }
    }
    if let Some(trouble) = trouble {
        eprintln!("note: phones and tablets could not be listed: {trouble}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICECTL: &str = r#"{"info":{"outcome":"success"},"result":{"devices":[
        {"identifier":"CAFB815E-5EE5-5369-ADD5-6C1EE9D020FD",
         "connectionProperties":{"pairingState":"paired","transportType":"localNetwork",
            "tunnelState":"disconnected"},
         "deviceProperties":{"bootState":"booted","developerModeStatus":"enabled",
            "name":"iPhone (3)","osVersionNumber":"27.2.1"},
         "hardwareProperties":{"deviceType":"iPhone","marketingName":"iPhone 14",
            "platform":"iOS","reality":"physical","udid":"00008110-00194D403AB8401E"}},
        {"identifier":"D35F785A-469F-4B82-BBDE-613631318143",
         "connectionProperties":{"pairingState":"paired","transportType":"sameMachine"},
         "deviceProperties":{"bootState":"booted","name":"iPhone 17","osVersionNumber":"27.2"},
         "hardwareProperties":{"deviceType":"iPhone","marketingName":"iPhone 17",
            "platform":"iOS","reality":"simulated","udid":"D35F785A-469F-4B82-BBDE-613631318143"}},
        {"identifier":"11111111-2222-3333-4444-555555555555",
         "connectionProperties":{"pairingState":"paired"},
         "deviceProperties":{"name":"Studio iPad","osVersionNumber":"27.1"},
         "hardwareProperties":{"deviceType":"iPad","marketingName":"iPad Pro 13-inch (M4)",
            "platform":"iOS","reality":"physical","udid":"00008112-000A1B2C3D4E5F60"}},
        {"identifier":"AAAA","connectionProperties":{"pairingState":"paired","transportType":"wired"},
         "deviceProperties":{"name":"Watch","osVersionNumber":"12.0"},
         "hardwareProperties":{"deviceType":"appleWatch","platform":"watchOS",
            "reality":"physical","udid":"AAAA"}}
    ]}}"#;

    const SIMCTL: &str = r#"{"devices":{
        "com.apple.CoreSimulator.SimRuntime.iOS-27-2":[
            {"udid":"D35F785A-469F-4B82-BBDE-613631318143","isAvailable":true,
             "deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17",
             "state":"Booted","name":"iPhone 17"},
            {"udid":"C5A6A38E-FAD4-461B-951B-597E430C0024","isAvailable":true,
             "deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro",
             "state":"Shutdown","name":"iPhone 18 Pro"}],
        "com.apple.CoreSimulator.SimRuntime.tvOS-27-0":[
            {"udid":"T","isAvailable":true,"state":"Shutdown","name":"Apple TV"}]
    }}"#;

    fn all() -> Vec<AppleDevice> {
        let mut devices = parse_devicectl(DEVICECTL).unwrap();
        devices.extend(parse_simctl(SIMCTL).unwrap());
        devices
    }

    #[test]
    fn devicectl_gives_the_phones_and_tablets_and_whether_each_is_connected() {
        let devices = parse_devicectl(DEVICECTL).unwrap();
        assert_eq!(devices.len(), 2, "no simulator and no watch: {devices:?}");
        let phone = &devices[0];
        assert_eq!(phone.udid, "00008110-00194D403AB8401E");
        assert_eq!(phone.name, "iPhone (3)");
        assert_eq!(phone.model, "iPhone 14");
        assert_eq!(phone.os, "iOS 27.2.1");
        assert!(phone.ready);
        assert_eq!(phone.state, "connected over the network");
        assert_eq!(phone.describe(), "iPhone (3), an iPhone 14 on iOS 27.2.1");
        let ipad = &devices[1];
        assert!(!ipad.ready, "an iPad with no connection takes no build");
        assert_eq!(ipad.state, "not connected");
        assert_eq!(ipad.sdk(), IosSdk::Device);
    }

    #[test]
    fn simctl_gives_the_ios_simulators_and_which_are_booted() {
        let simulators = parse_simctl(SIMCTL).unwrap();
        assert_eq!(simulators.len(), 2, "no tvOS: {simulators:?}");
        assert_eq!(simulators[0].name, "iPhone 17");
        assert_eq!(simulators[0].os, "iOS 27.2");
        assert!(simulators[0].ready);
        assert_eq!(
            simulators[0].describe(),
            "an iPhone 17 simulator on iOS 27.2"
        );
        assert_eq!(simulators[1].model, "iPhone 18 Pro");
        assert_eq!(simulators[1].state, "shut down");
        assert!(!simulators[1].ready);
        assert_eq!(simulators[1].sdk(), IosSdk::Simulator);
    }

    #[test]
    fn a_run_goes_to_the_connected_phone_before_a_simulator() {
        let devices = all();
        assert_eq!(pick(&devices, None).unwrap().name, "iPhone (3)");
        // With no phone connected, the booted simulator.
        let simulators: Vec<AppleDevice> = devices
            .iter()
            .filter(|d| d.kind == Kind::Simulator || !d.ready)
            .cloned()
            .collect();
        assert_eq!(pick(&simulators, None).unwrap().name, "iPhone 17");
        // With nothing ready, the user is told what there is.
        let idle: Vec<AppleDevice> = devices.iter().filter(|d| !d.ready).cloned().collect();
        let why = pick(&idle, None).unwrap_err();
        assert!(why.contains("no iPhone or iPad is connected"), "{why}");
        assert!(why.contains("iPhone 18 Pro"), "{why}");
    }

    #[test]
    fn a_run_names_its_device_by_udid_or_name_and_two_ready_ones_need_naming() {
        let devices = all();
        let by_udid = pick(&devices, Some("c5a6a38e-fad4-461b-951b-597e430c0024")).unwrap();
        assert_eq!(by_udid.name, "iPhone 18 Pro");
        assert_eq!(
            pick(&devices, Some("studio ipad")).unwrap().model,
            "iPad Pro 13-inch (M4)"
        );
        assert!(
            pick(&devices, Some("Pixel 9"))
                .unwrap_err()
                .contains("no device is called")
        );
        let mut two = devices.clone();
        two.push(AppleDevice {
            name: "iPhone (4)".into(),
            udid: "X".into(),
            ..devices[0].clone()
        });
        assert!(
            pick(&two, None)
                .unwrap_err()
                .contains("more than one iPhone or iPad")
        );
        let mut twins = devices.clone();
        twins.push(AppleDevice {
            udid: "Y".into(),
            ..devices[0].clone()
        });
        assert!(
            pick(&twins, Some("iPhone (3)"))
                .unwrap_err()
                .contains("by its UDID")
        );
    }

    #[test]
    fn a_device_is_reached_through_xcodes_tunnel() {
        let connected = r#"{"result":{"connectionProperties":{"tunnelIPAddress":"fd00::1"}}}"#;
        assert_eq!(tunnel_address(connected).as_deref(), Some("fd00::1"));
        assert_eq!(
            tunnel_address(r#"{"result":{"connectionProperties":{}}}"#),
            None
        );
    }

    #[test]
    fn a_locked_device_says_so() {
        let state = |required: bool| {
            format!(
                r#"{{"info":{{"outcome":"success"}},"result":{{"deviceIdentifier":"X",
                "passcodeRequired":{required},"unlockedSinceBoot":true}}}}"#
            )
        };
        assert_eq!(passcode_required(&state(true)), Some(true));
        assert_eq!(passcode_required(&state(false)), Some(false));
        assert_eq!(passcode_required("{}"), None);
    }

    #[test]
    fn a_panic_in_the_console_is_a_crash() {
        assert!(is_crash("thread '<unnamed>' panicked at crates/a.rs:1:2:"));
        assert!(is_crash(
            "fatal runtime error: failed to initiate panic, error 5, aborting"
        ));
        assert!(!is_crash(
            "2026-12-04T14:51:02Z  INFO ackee_engine::runner: the first frame is drawn"
        ));
    }

    #[test]
    fn the_team_comes_from_the_flag_then_the_manifest_then_the_environment() {
        assert_eq!(
            team(Some("AAA"), Some("BBB"), Some("CCC")).as_deref(),
            Some("AAA")
        );
        assert_eq!(team(None, Some("BBB"), Some("CCC")).as_deref(), Some("BBB"));
        assert_eq!(team(None, Some(" "), Some("CCC")).as_deref(), Some("CCC"));
        assert_eq!(team(None, None, None), None);
    }

    #[test]
    fn a_development_build_gets_a_bundle_id_of_the_team() {
        assert_eq!(
            development_bundle_id("platformer_rust", "AB12CD34EF"),
            "dev.ackee.platformer-rust.ab12cd34ef"
        );
        assert_eq!(
            development_bundle_id("My Game!", "X"),
            "dev.ackee.my-game.x"
        );
    }

    #[test]
    fn a_file_the_game_wrote_comes_back_from_its_documents() {
        let devices = all();
        let phone = &devices[0];
        let out = Path::new("/dist/game-ios");
        let to = pulled_path(out, "shots/frame.png");
        assert_eq!(to, Path::new("/dist/game-ios/pulled/shots/frame.png"));
        // A path cannot climb out of the pulled folder.
        assert_eq!(
            pulled_path(out, "../../etc/x"),
            Path::new("/dist/game-ios/pulled/etc/x")
        );
        let args = pull_args(phone, "dev.game", "shots/frame.png", &to);
        assert_eq!(
            args,
            [
                "devicectl",
                "device",
                "copy",
                "from",
                "--device",
                phone.udid.as_str(),
                "--domain-type",
                "appDataContainer",
                "--domain-identifier",
                "dev.game",
                "--source",
                "Documents/shots/frame.png",
                "--destination",
                to.to_str().unwrap()
            ]
        );
    }

    #[test]
    fn the_build_install_and_launch_commands() {
        let devices = all();
        let phone = &devices[0];
        let simulator = devices.iter().find(|d| d.name == "iPhone 17").unwrap();
        let out = Path::new("/dist/game-ios");

        let project = out.join("game.xcodeproj");
        let build = xcodebuild_args(&project, "game", IosSdk::Device, out, Some(&phone.udid));
        assert_eq!(
            build[..6],
            [
                "-project",
                project.to_str().unwrap(),
                "-scheme",
                "game",
                "-sdk",
                "iphoneos"
            ]
        );
        // The device is the destination, which Xcode registers on the team if it must.
        assert!(build.contains(&format!("id={}", phone.udid)));
        assert!(build.contains(&"-allowProvisioningUpdates".to_owned()));
        assert!(build.contains(&"-allowProvisioningDeviceRegistration".to_owned()));
        assert_eq!(
            *build.last().unwrap(),
            format!("SYMROOT={}", out.join("build").display())
        );
        let build = xcodebuild_args(&project, "game", IosSdk::Simulator, out, None);
        assert_eq!(build[2], "-target");
        assert!(!build.contains(&"-allowProvisioningUpdates".to_owned()));
        let app = built_app(out, "game", IosSdk::Simulator);
        assert_eq!(
            app,
            Path::new("/dist/game-ios/build/Release-iphonesimulator/game.app")
        );

        assert_eq!(
            install_args(simulator, &app),
            ["simctl", "install", &simulator.udid, app.to_str().unwrap()]
        );
        assert_eq!(
            install_args(phone, &app)[..6],
            [
                "devicectl",
                "device",
                "install",
                "app",
                "--device",
                phone.udid.as_str()
            ]
        );

        let game_args = ["--frames".to_owned(), "120".to_owned()];
        let log = [("ACKEE_LOG".to_owned(), "info".to_owned())];
        let (args, env) = launch_args(simulator, "dev.game", &game_args, &log);
        assert_eq!(
            args,
            [
                "simctl",
                "launch",
                "--console",
                "--terminate-running-process",
                simulator.udid.as_str(),
                "dev.game",
                "--frames",
                "120"
            ]
        );
        assert_eq!(
            env,
            [("SIMCTL_CHILD_ACKEE_LOG".to_owned(), "info".to_owned())]
        );
        let (args, env) = launch_args(phone, "dev.game", &game_args, &log);
        assert!(env.is_empty());
        let tail = &args[args.len() - 6..];
        assert_eq!(
            tail,
            [
                "--environment-variables",
                r#"{"ACKEE_LOG":"info"}"#,
                "dev.game",
                "--",
                "--frames",
                "120"
            ]
        );
        assert!(args.contains(&"--console".to_owned()));
    }
}

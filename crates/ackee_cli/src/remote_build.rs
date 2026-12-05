//! `ackee package --target macos|ios --remote <mac>` (Phase 100A6): a build on a Mac reached
//! over SSH, from Windows, Linux or another Mac.
//!
//! Apple's linker, `codesign` and Xcode run only on macOS, so everything a Mac must do happens
//! there and the rest stays here:
//!
//! 1. The Mac is measured (`sysctl hw.memsize`): its memory chooses how many compile jobs run
//!    at once, unless `[ios] remote_jobs` says. An 8 GB Mac runs two.
//! 2. The engine's sources, and the project when it lives outside the engine, are copied to
//!    `~/ackee-remote` on the Mac, with `rsync` where this machine has it (only what changed
//!    goes) and `tar` over SSH where it does not (Windows has `tar` and `ssh`, not `rsync`):
//!    `tar` sends everything each time and leaves on the Mac a file removed here.
//!    Build products (`target`, `dist`, `build`) and `.git` stay behind on both sides.
//! 3. The Mac builds the CLI and runs the same `ackee package` a Mac user runs, with debug
//!    information as line tables only. For iOS it then builds the Xcode project with
//!    `xcodebuild`: an `.app` for the Simulator, or an `.ipa` for devices, signed by the
//!    developer's team from `[ios] team`. Everything is wrapped in `/usr/bin/time -l`, so the
//!    log ends with the build's time and peak memory.
//! 4. The products (the `.app` or `.ipa`) and the log come back to `--out`.
//!
//! Compiled code stays on the Mac between builds (`~/ackee-remote/engine/target`), so the
//! second build compiles only what changed. Certificates and provisioning profiles stay in the
//! Mac's keychain and Xcode: Ackee never reads them and never signs in to an Apple account.
//! SSH must log in with a key or an agent (`BatchMode`), never a password prompt.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::doctor_apple::{Mac, RemoteMac, jobs_for_memory};

/// The folder in the Mac's home that remote builds work in.
pub const REMOTE_ROOT: &str = "ackee-remote";

/// Directory names never copied to the Mac: build products and version control. A source
/// folder of the engine or a project never has one of these names.
const LEFT_BEHIND: [&str; 6] = [
    "target",
    "dist",
    "build",
    ".git",
    "node_modules",
    ".DS_Store",
];

/// The flags of `ackee package` the Mac's run is given as they were given here.
pub const FORWARDED_SWITCHES: [&str; 2] = ["--simulator", "--chunk"];
pub const FORWARDED_VALUES: [&str; 3] = ["--build-id", "--sign", "--entitlements"];

/// What the Mac builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppleTarget {
    Macos,
    /// iOS and iPadOS: for the Simulator, or for devices.
    Ios {
        simulator: bool,
    },
}

impl AppleTarget {
    fn name(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Ios { .. } => "ios",
        }
    }
}

/// One remote build, before anything runs.
#[derive(Debug, Clone)]
pub struct RemoteBuild {
    /// `user@host`, or a host in `~/.ssh/config`.
    pub host: String,
    pub target: AppleTarget,
    /// This engine checkout.
    pub engine: PathBuf,
    /// The project, inside the engine or not.
    pub project: PathBuf,
    /// The project's name (`[project] name`), which names its folders on the Mac.
    pub name: String,
    /// Where the products come back to.
    pub out: PathBuf,
    /// `[ios] remote_jobs`; chosen from the Mac's memory when `None`.
    pub jobs: Option<u32>,
    /// `[ios] team`, which a device build signs with.
    pub team: Option<String>,
    /// The `ackee package` flags passed on.
    pub forward: Vec<String>,
}

/// Quotes `text` for a POSIX shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

impl RemoteBuild {
    /// The project's folder relative to the engine's, when it is inside the engine (as the
    /// samples are), with forward slashes.
    fn project_in_engine(&self) -> Option<String> {
        let relative = self.project.strip_prefix(&self.engine).ok()?;
        Some(
            relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }

    /// The project on the Mac, relative to [`REMOTE_ROOT`].
    pub fn project_on_mac(&self) -> String {
        match self.project_in_engine() {
            Some(inside) if inside.is_empty() => "engine".to_owned(),
            Some(inside) => format!("engine/{inside}"),
            None => format!("projects/{}", self.name),
        }
    }

    /// `<name>-<target>`, which names the package's folder and the products' on the Mac.
    fn label(&self) -> String {
        format!("{}-{}", self.name, self.target.name())
    }

    /// Fails before anything is copied when the build cannot succeed.
    pub fn check(&self) -> Result<(), String> {
        if self.target == (AppleTarget::Ios { simulator: false }) && self.team.is_none() {
            return Err(
                "a device build over --remote is signed by your developer team: set `[ios] team` \
                 in ackee.toml (your Team ID from developer.apple.com), or build for the \
                 Simulator with --simulator"
                    .into(),
            );
        }
        Ok(())
    }

    /// The shell script the Mac runs, read by `bash` from standard input.
    pub fn script(&self, jobs: u32) -> String {
        let label = self.label();
        let name = &self.name;
        let mut package = format!(
            "./target/release/ackee package \"$R\"/{} --target {} --out \"$OUT\"",
            quote(&self.project_on_mac()),
            self.target.name()
        );
        for flag in &self.forward {
            package.push(' ');
            package.push_str(&quote(flag));
        }
        let products = match self.target {
            AppleTarget::Macos => "cp -R \"$OUT\"/*.app \"$PRODUCTS\"/\n".to_owned(),
            AppleTarget::Ios { simulator } => {
                let (sdk, extra) = if simulator {
                    ("iphonesimulator", "")
                } else {
                    ("iphoneos", " -allowProvisioningUpdates")
                };
                let built = format!("\"$R\"/xcode/{label}/Release-{sdk}");
                let xcodebuild = format!(
                    "xcodebuild -project \"$OUT\"/{project} -target {target} -configuration \
                     Release -sdk {sdk}{extra} SYMROOT=\"$R\"/xcode/{label} \
                     OBJROOT=\"$R\"/xcode/{label}/obj build\n",
                    project = quote(&format!("{name}.xcodeproj")),
                    target = quote(name),
                );
                let app = quote(&format!("{name}.app"));
                if simulator {
                    format!("{xcodebuild}ditto {built}/{app} \"$PRODUCTS\"/{app}\n")
                } else {
                    // An .ipa is the signed app in a `Payload` folder, zipped.
                    format!(
                        "{xcodebuild}rm -rf \"$R\"/xcode/{label}/ipa\n\
                         mkdir -p \"$R\"/xcode/{label}/ipa/Payload\n\
                         ditto {built}/{app} \"$R\"/xcode/{label}/ipa/Payload/{app}\n\
                         (cd \"$R\"/xcode/{label}/ipa && zip -qry \"$PRODUCTS\"/{ipa} Payload)\n",
                        ipa = quote(&format!("{name}.ipa")),
                    )
                }
            }
        };
        format!(
            "set -eo pipefail\n\
             export PATH=\"$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"\n\
             R=\"$HOME\"/{REMOTE_ROOT}\n\
             OUT=\"$R\"/package/{label}\n\
             PRODUCTS=\"$R\"/products/{label}\n\
             rm -rf \"$PRODUCTS\"\n\
             mkdir -p \"$PRODUCTS\" \"$R\"/xcode\n\
             cat > \"$R\"/build-{label}.sh <<'ACKEE_BUILD'\n\
             set -eo pipefail\n\
             export CARGO_BUILD_JOBS={jobs}\n\
             export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only\n\
             export CARGO_PROFILE_DEV_DEBUG=line-tables-only\n\
             cd \"$R\"/engine\n\
             cargo build --release -p ackee_cli\n\
             {package}\n\
             {products}\
             ACKEE_BUILD\n\
             export R OUT PRODUCTS\n\
             echo \"building {label} on $(hostname -s) with {jobs} compile jobs\"\n\
             /usr/bin/time -l /bin/bash \"$R\"/build-{label}.sh 2>&1 | tee \"$PRODUCTS\"/build.log\n"
        )
    }
}

/// How long the build took and its peak memory, from the `/usr/bin/time -l` lines that end
/// the log: `<seconds> real ...` and `<bytes> maximum resident set size`.
pub fn time_and_memory(log: &str) -> Option<(f64, u64)> {
    let mut seconds = None;
    let mut bytes = None;
    for line in log.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let [value, "real", ..] = words.as_slice() {
            seconds = value.parse().ok().or(seconds);
        }
        if line.trim_end().ends_with("maximum resident set size")
            && let Some(value) = words.first()
        {
            bytes = value.parse().ok().or(bytes);
        }
    }
    Some((seconds?, bytes?))
}

/// How files cross to and from the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    /// Only what changed, and what was removed here is removed there.
    Rsync,
    /// Everything, each time: for a machine without `rsync`.
    Tar,
}

impl Transfer {
    /// `rsync` when this machine has it.
    pub fn available() -> Self {
        let found = Command::new("rsync")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if found { Self::Rsync } else { Self::Tar }
    }
}

const SSH_OPTIONS: [&str; 4] = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"];

/// The `rsync` command that copies the folder `local` to `remote` (relative to the Mac's home)
/// on `host`, leaving [`LEFT_BEHIND`] out and removing there what is gone here.
pub fn rsync_up(host: &str, local: &Path, remote: &str) -> Vec<String> {
    let mut args = vec![
        "rsync".to_owned(),
        "-az".to_owned(),
        "--delete".to_owned(),
        "-e".to_owned(),
        format!("ssh {}", SSH_OPTIONS.join(" ")),
    ];
    for name in LEFT_BEHIND {
        args.push(format!("--exclude={name}"));
    }
    args.push(format!("{}/", crate::paths::forward_slashes(local)));
    args.push(format!("{host}:{remote}/"));
    args
}

fn run(what: &str, command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("{what}: cannot run `{:?}`: {e}", command.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

fn ssh(host: &str) -> Command {
    let mut command = Command::new("ssh");
    command.args(SSH_OPTIONS).arg(host);
    command
}

/// Copies `local` to `remote` on the Mac.
fn send(transfer: Transfer, host: &str, local: &Path, remote: &str) -> Result<(), String> {
    match transfer {
        Transfer::Rsync => {
            let args = rsync_up(host, local, remote);
            run(
                &format!("copying {} to the Mac", local.display()),
                Command::new(&args[0]).args(&args[1..]),
            )
        }
        Transfer::Tar => {
            let mut tar = Command::new("tar");
            for name in LEFT_BEHIND {
                tar.arg(format!("--exclude={name}"));
            }
            let mut tar = tar
                .args(["-czf", "-", "-C"])
                .arg(local)
                .arg(".")
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| format!("cannot run tar: {e}"))?;
            let stdout = tar.stdout.take().expect("piped");
            let remote = quote(remote);
            let status = ssh(host)
                .arg(format!("mkdir -p {remote} && tar -xzf - -C {remote}"))
                .stdin(stdout)
                .status()
                .map_err(|e| format!("cannot run ssh: {e}"))?;
            let packed = tar.wait().map_err(|e| e.to_string())?;
            if status.success() && packed.success() {
                Ok(())
            } else {
                Err(format!("copying {} to the Mac failed", local.display()))
            }
        }
    }
}

/// Copies `remote` on the Mac into `local`, adding to what is there.
fn fetch(transfer: Transfer, host: &str, remote: &str, local: &Path) -> Result<(), String> {
    std::fs::create_dir_all(local)
        .map_err(|e| format!("cannot create `{}`: {e}", local.display()))?;
    match transfer {
        Transfer::Rsync => run(
            "bringing the build back",
            Command::new("rsync")
                .args(["-az", "-e"])
                .arg(format!("ssh {}", SSH_OPTIONS.join(" ")))
                .arg(format!("{host}:{remote}/"))
                .arg(format!("{}/", crate::paths::forward_slashes(local))),
        ),
        Transfer::Tar => {
            let mut fetching = ssh(host)
                .arg(format!("tar -czf - -C {} .", quote(remote)))
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| format!("cannot run ssh: {e}"))?;
            let stdout = fetching.stdout.take().expect("piped");
            let status = Command::new("tar")
                .args(["-xzf", "-", "-C"])
                .arg(local)
                .stdin(stdout)
                .status()
                .map_err(|e| format!("cannot run tar: {e}"))?;
            let sent = fetching.wait().map_err(|e| e.to_string())?;
            if status.success() && sent.success() {
                Ok(())
            } else {
                Err("bringing the build back failed".into())
            }
        }
    }
}

/// A project's `Cargo.toml` with this engine's path replaced by the Mac's: a project outside
/// the engine names the SDK by its absolute path (`ackee = { path = "<engine>/sdk/rust/ackee" }`).
pub fn cargo_for_mac(cargo: &str, engine: &Path, engine_on_mac: &str) -> String {
    let here = crate::paths::forward_slashes(engine);
    let here = here.trim_end_matches('/');
    let mut text = cargo.replace(here, engine_on_mac);
    // Windows paths in a TOML basic string may be written with doubled backslashes.
    let escaped = engine.to_string_lossy().replace('\\', "\\\\");
    if escaped.contains("\\\\") {
        text = text.replace(&escaped, engine_on_mac);
    }
    text
}

/// Runs the build: measures, copies, builds and brings the products back to `out`.
pub fn build(remote: &RemoteBuild) -> Result<(), String> {
    remote.check()?;
    let mac = RemoteMac {
        host: remote.host.clone(),
    };
    let home = mac
        .run("echo \"$HOME\"")
        .map(|text| text.trim().to_owned())
        .filter(|home| home.starts_with('/'))
        .ok_or_else(|| {
            format!(
                "cannot reach `{}`: check that the Mac is on and that `ssh {}` logs in with a \
                 key (`ackee doctor {} --remote {}` says what it lacks)",
                remote.host,
                remote.host,
                remote.target.name(),
                remote.host
            )
        })?;
    let jobs = match remote.jobs {
        Some(jobs) => jobs.max(1),
        None => mac
            .run("sysctl -n hw.memsize")
            .and_then(|text| text.trim().parse().ok())
            .map_or(2, jobs_for_memory),
    };
    let transfer = Transfer::available();
    println!(
        "building on {} ({} compile jobs), copying with {}",
        remote.host,
        jobs,
        match transfer {
            Transfer::Rsync => "rsync",
            Transfer::Tar => "tar (everything each time: install rsync to copy only changes)",
        }
    );
    send(
        transfer,
        &remote.host,
        &remote.engine,
        &format!("{REMOTE_ROOT}/engine"),
    )?;
    if remote.project_in_engine().is_none() {
        let on_mac = remote.project_on_mac();
        send(
            transfer,
            &remote.host,
            &remote.project,
            &format!("{REMOTE_ROOT}/{on_mac}"),
        )?;
        let cargo = remote.project.join("Cargo.toml");
        if let Ok(text) = std::fs::read_to_string(&cargo) {
            let rewritten = cargo_for_mac(
                &text,
                &remote.engine,
                &format!("{home}/{REMOTE_ROOT}/engine"),
            );
            let mut writing = ssh(&remote.host)
                .arg(format!(
                    "cat > {}",
                    quote(&format!("{REMOTE_ROOT}/{on_mac}/Cargo.toml"))
                ))
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| format!("cannot run ssh: {e}"))?;
            writing
                .stdin
                .take()
                .expect("piped")
                .write_all(rewritten.as_bytes())
                .map_err(|e| format!("cannot send Cargo.toml: {e}"))?;
            if !writing.wait().is_ok_and(|status| status.success()) {
                return Err("cannot write the project's Cargo.toml on the Mac".into());
            }
        }
    }
    let mut building = ssh(&remote.host)
        .args(["/bin/bash", "-s"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run ssh: {e}"))?;
    building
        .stdin
        .take()
        .expect("piped")
        .write_all(remote.script(jobs).as_bytes())
        .map_err(|e| format!("cannot send the build script: {e}"))?;
    let built = building.wait().map_err(|e| e.to_string())?;
    let products = format!("{REMOTE_ROOT}/products/{}", remote.label());
    // The log comes back whether or not the build worked.
    fetch(transfer, &remote.host, &products, &remote.out)?;
    let log = std::fs::read_to_string(remote.out.join("build.log")).unwrap_or_default();
    if let Some((seconds, bytes)) = time_and_memory(&log) {
        println!(
            "  the Mac took {:.0} s with a peak of {:.1} GB",
            seconds,
            bytes as f64 / f64::from(1u32 << 30)
        );
    }
    if !built.success() {
        return Err(format!(
            "the build on {} failed; its log is {}",
            remote.host,
            remote.out.join("build.log").display()
        ));
    }
    println!("built on {}: {}", remote.host, remote.out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_of(target: AppleTarget, project: &str) -> RemoteBuild {
        RemoteBuild {
            host: "me@mac.local".into(),
            target,
            engine: PathBuf::from("/src/ackee"),
            project: PathBuf::from(project),
            name: "spinner".into(),
            out: PathBuf::from("/src/out"),
            jobs: None,
            team: Some("ABCDE12345".into()),
            forward: vec!["--build-id".into(), "b1".into()],
        }
    }

    #[test]
    fn a_project_inside_the_engine_is_found_there_and_one_outside_has_its_own_folder() {
        let inside = build_of(AppleTarget::Macos, "/src/ackee/samples/spinner_rust");
        assert_eq!(inside.project_on_mac(), "engine/samples/spinner_rust");
        let outside = build_of(AppleTarget::Macos, "/games/spinner");
        assert_eq!(outside.project_on_mac(), "projects/spinner");
    }

    #[test]
    fn the_script_builds_with_the_jobs_and_line_tables_and_times_the_build() {
        let script = build_of(AppleTarget::Macos, "/src/ackee/samples/spinner_rust").script(2);
        assert!(script.contains("export CARGO_BUILD_JOBS=2\n"), "{script}");
        assert!(script.contains("CARGO_PROFILE_RELEASE_DEBUG=line-tables-only"));
        assert!(script.contains(
            "ackee package \"$R\"/'engine/samples/spinner_rust' --target macos --out \"$OUT\" '--build-id' 'b1'"
        ));
        assert!(script.contains("/usr/bin/time -l /bin/bash"));
        assert!(script.contains("tee \"$PRODUCTS\"/build.log"));
        assert!(script.contains("cp -R \"$OUT\"/*.app \"$PRODUCTS\"/"));
        assert!(!script.contains("xcodebuild"));
        // The heredoc is quoted, so `$R` is expanded when the inner script runs, not before.
        assert!(script.contains("<<'ACKEE_BUILD'\n"));
        assert!(script.contains("\nACKEE_BUILD\n"));
    }

    #[test]
    fn ios_builds_an_app_for_the_simulator_and_an_ipa_for_devices() {
        let simulator = build_of(AppleTarget::Ios { simulator: true }, "/games/spinner").script(3);
        assert!(
            simulator.contains("-sdk iphonesimulator SYMROOT"),
            "{simulator}"
        );
        assert!(
            simulator
                .contains("ditto \"$R\"/xcode/spinner-ios/Release-iphonesimulator/'spinner.app'")
        );
        assert!(!simulator.contains(".ipa"));
        let device = build_of(AppleTarget::Ios { simulator: false }, "/games/spinner").script(3);
        assert!(
            device.contains("-sdk iphoneos -allowProvisioningUpdates"),
            "{device}"
        );
        assert!(device.contains("zip -qry \"$PRODUCTS\"/'spinner.ipa' Payload"));
    }

    #[test]
    fn a_device_build_needs_a_team_and_a_simulator_build_does_not() {
        let mut device = build_of(AppleTarget::Ios { simulator: false }, "/games/spinner");
        device.team = None;
        assert!(device.check().unwrap_err().contains("[ios] team"));
        let mut simulator = build_of(AppleTarget::Ios { simulator: true }, "/games/spinner");
        simulator.team = None;
        assert!(simulator.check().is_ok());
        assert!(
            build_of(AppleTarget::Macos, "/games/spinner")
                .check()
                .is_ok()
        );
    }

    #[test]
    fn rsync_copies_sources_only() {
        let args = rsync_up("mac", Path::new("/src/ackee"), "ackee-remote/engine");
        assert_eq!(&args[..3], ["rsync", "-az", "--delete"]);
        assert_eq!(args[4], "ssh -o BatchMode=yes -o ConnectTimeout=10");
        for name in ["target", ".git", "dist", "build"] {
            assert!(args.contains(&format!("--exclude={name}")), "{args:?}");
        }
        assert_eq!(
            args[args.len() - 2..],
            ["/src/ackee/", "mac:ackee-remote/engine/"]
        );
    }

    #[test]
    fn time_and_peak_memory_come_from_the_log() {
        let log = "Finished `release` profile\n      612.34 real       900.10 user        80.02 sys\n\
                   5368709120  maximum resident set size\n         0  average shared memory size\n";
        assert_eq!(time_and_memory(log), Some((612.34, 5_368_709_120)));
        assert_eq!(time_and_memory("no timing here"), None);
    }

    #[test]
    fn a_projects_sdk_path_points_at_the_engine_on_the_mac() {
        let cargo = "[dependencies]\nackee = { path = \"D:/engine/sdk/rust/ackee\" }\n";
        assert_eq!(
            cargo_for_mac(
                cargo,
                Path::new("D:/engine"),
                "/Users/me/ackee-remote/engine"
            ),
            "[dependencies]\nackee = { path = \"/Users/me/ackee-remote/engine/sdk/rust/ackee\" }\n"
        );
    }

    #[test]
    fn quoting_survives_an_apostrophe() {
        assert_eq!(quote("it's"), "'it'\\''s'");
    }
}

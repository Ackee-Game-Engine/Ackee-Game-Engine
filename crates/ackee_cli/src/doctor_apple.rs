//! `ackee doctor macos` and `ackee doctor ios` (Phase 100A6): what a Mac has before a build
//! for Apple's platforms is tried, on this Mac or on one reached over SSH (`--remote`).
//!
//! It asks the Mac and installs nothing: the macOS version, Xcode (26 or newer, which App
//! Store uploads require since 28 April 2026), the iOS SDKs, the Rust targets, the free disk
//! space and the memory, from which a remote build's parallel jobs are chosen
//! ([`jobs_for_memory`]). Certificates and provisioning profiles are never read.

use ackee_launcher_core::probe::{Finding, Status, version_at_least};

/// The Xcode App Store Connect takes uploads from (since 28 April 2026).
pub const XCODE_NEEDED: &str = "26";
/// Under this much free space on the Mac the doctor warns: the engine's build products stay
/// there between builds.
const DISK_WANTED_GB: u64 = 40;

/// The Apple platform a build is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplePlatform {
    Macos,
    Ios,
}

impl ApplePlatform {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "macos" => Some(Self::Macos),
            "ios" => Some(Self::Ios),
            _ => None,
        }
    }

    /// The Rust targets a build for the platform needs installed.
    fn rust_targets(self) -> &'static [&'static str] {
        match self {
            Self::Macos => &["aarch64-apple-darwin"],
            Self::Ios => &["aarch64-apple-ios", "aarch64-apple-ios-sim"],
        }
    }
}

/// A Mac to ask: this one, or one over SSH. `run` gives a shell command's standard output
/// when it succeeds.
pub trait Mac {
    fn run(&self, command: &str) -> Option<String>;
}

/// This machine.
pub struct LocalMac;

impl Mac for LocalMac {
    fn run(&self, command: &str) -> Option<String> {
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// A Mac over SSH (`user@host`, or a host from `~/.ssh/config`). `BatchMode` means a key or
/// an agent, never a password prompt the doctor would hang on.
pub struct RemoteMac {
    pub host: String,
}

impl Mac for RemoteMac {
    fn run(&self, command: &str) -> Option<String> {
        let output = std::process::Command::new("ssh")
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
            .arg(&self.host)
            .arg(command)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// How many compile jobs a build on a Mac with `bytes` of memory runs at once: one for every
/// 3 GB, at least one. An 8 GB Mac gets two, which builds the villa without running out of
/// memory (`[ios] remote_jobs` overrides it).
pub fn jobs_for_memory(bytes: u64) -> u32 {
    u32::try_from((bytes / (3 << 30)).max(1)).unwrap_or(u32::MAX)
}

/// A non-interactive SSH shell may not have rustup on its `PATH`.
const WITH_CARGO: &str = "PATH=\"$HOME/.cargo/bin:$PATH\"; ";

fn finding(id: &str, title: &str, status: Status, detail: String, fix: &str) -> Finding {
    Finding {
        id: id.to_owned(),
        title: title.to_owned(),
        status,
        detail,
        fix: if status == Status::Ok {
            String::new()
        } else {
            fix.to_owned()
        },
    }
}

/// Everything the doctor finds on `mac` for a build for `platform`.
pub fn findings(mac: &dyn Mac, platform: ApplePlatform) -> Vec<Finding> {
    let Some(macos) = mac.run("sw_vers -productVersion") else {
        return vec![finding(
            "mac",
            "Mac",
            Status::Missing,
            "the Mac did not answer, or is not a Mac".into(),
            "check that the Mac is on, that `ssh <mac>` logs in with a key, and that it runs macOS",
        )];
    };
    let mut out = Vec::new();
    let macos = macos.trim().to_owned();
    let minimum = ackee_project::MACOS_MINIMUM;
    out.push(if version_at_least(&macos, minimum) {
        finding("macos", "macOS", Status::Ok, format!("macOS {macos}"), "")
    } else {
        finding(
            "macos",
            "macOS",
            Status::Missing,
            format!("macOS {macos}; Ackee needs macOS {minimum} or newer"),
            "update macOS in System Settings > General > Software Update",
        )
    });

    // `xcodebuild -version` says "Xcode 26.1"; with only the command-line tools it fails.
    let xcode = mac
        .run("xcodebuild -version")
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("Xcode ").map(str::to_owned))
        })
        .map(|version| version.trim().to_owned());
    const XCODE_FIX: &str = "install Xcode 26 or newer from the App Store, open it once, and run \
         `sudo xcode-select -s /Applications/Xcode.app`";
    out.push(match (&xcode, platform) {
        (Some(version), _) if version_at_least(version, XCODE_NEEDED) => {
            finding("xcode", "Xcode", Status::Ok, format!("Xcode {version}"), "")
        }
        (Some(version), ApplePlatform::Ios) => finding(
            "xcode",
            "Xcode",
            Status::Missing,
            format!("Xcode {version}; uploads to App Store Connect need Xcode {XCODE_NEEDED} or newer"),
            XCODE_FIX,
        ),
        (None, ApplePlatform::Ios) => finding(
            "xcode",
            "Xcode",
            Status::Missing,
            "Xcode is not installed or not selected; an iOS build needs it".into(),
            XCODE_FIX,
        ),
        (Some(version), ApplePlatform::Macos) => finding(
            "xcode",
            "Xcode",
            Status::Warning,
            format!("Xcode {version}: a .app builds, but notarizing for the Mac App Store wants Xcode {XCODE_NEEDED}"),
            XCODE_FIX,
        ),
        (None, ApplePlatform::Macos) => {
            // A .app needs only a linker and codesign: the command-line tools are enough.
            if mac.run("xcrun --find clang").is_some() {
                finding(
                    "xcode",
                    "Xcode",
                    Status::Warning,
                    "the command-line tools without Xcode: enough for a .app".into(),
                    XCODE_FIX,
                )
            } else {
                finding(
                    "xcode",
                    "Xcode",
                    Status::Missing,
                    "neither Xcode nor its command-line tools: nothing to link with".into(),
                    "run `xcode-select --install` on the Mac, or install Xcode",
                )
            }
        }
    });

    if platform == ApplePlatform::Ios {
        for (sdk, title) in [
            ("iphoneos", "iOS SDK"),
            ("iphonesimulator", "Simulator SDK"),
        ] {
            out.push(
                match mac.run(&format!("xcrun --sdk {sdk} --show-sdk-version")) {
                    Some(version) => finding(
                        sdk,
                        title,
                        Status::Ok,
                        format!("{} {}", title, version.trim()),
                        "",
                    ),
                    None => finding(
                        sdk,
                        title,
                        Status::Missing,
                        format!("Xcode has no {title}"),
                        "in Xcode, Settings > Components, install the iOS platform",
                    ),
                },
            );
        }
    }

    let installed = mac.run(&format!("{WITH_CARGO}rustup target list --installed"));
    match installed {
        None => out.push(finding(
            "rust",
            "Rust",
            Status::Missing,
            "rustup is not installed on the Mac".into(),
            "install Rust from https://rustup.rs on the Mac",
        )),
        Some(list) => {
            let have: Vec<&str> = list.lines().map(str::trim).collect();
            let missing: Vec<&str> = platform
                .rust_targets()
                .iter()
                .copied()
                .filter(|target| !have.contains(target))
                .collect();
            out.push(if missing.is_empty() {
                finding(
                    "rust-targets",
                    "Rust targets",
                    Status::Ok,
                    platform.rust_targets().join(", "),
                    "",
                )
            } else {
                finding(
                    "rust-targets",
                    "Rust targets",
                    Status::Missing,
                    format!("missing {}", missing.join(", ")),
                    &format!("run `rustup target add {}` on the Mac", missing.join(" ")),
                )
            });
        }
    }

    out.push(
        match mac
            .run("df -Pk \"$HOME\"")
            .and_then(|text| crate::doctor::df_free(&text))
        {
            Some(bytes) => {
                let gb = bytes / (1 << 30);
                if gb >= DISK_WANTED_GB {
                    finding(
                        "disk",
                        "Disk space",
                        Status::Ok,
                        format!("{gb} GB free"),
                        "",
                    )
                } else {
                    finding(
                        "disk",
                        "Disk space",
                        Status::Warning,
                        format!(
                            "{gb} GB free: builds kept between runs can take {DISK_WANTED_GB} GB"
                        ),
                        "free some space on the Mac",
                    )
                }
            }
            None => finding(
                "disk",
                "Disk space",
                Status::Warning,
                "could not measure the free space".into(),
                "check `df -h ~` on the Mac",
            ),
        },
    );

    out.push(
        match mac
            .run("sysctl -n hw.memsize")
            .and_then(|text| text.trim().parse::<u64>().ok())
        {
            Some(bytes) => finding(
                "memory",
                "Memory",
                Status::Ok,
                format!(
                    "{} GB: builds run {} compile jobs at once",
                    bytes / (1 << 30),
                    jobs_for_memory(bytes)
                ),
                "",
            ),
            None => finding(
                "memory",
                "Memory",
                Status::Warning,
                "could not read the memory size; builds run 1 job at a time".into(),
                "set `[ios] remote_jobs` in ackee.toml",
            ),
        },
    );
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A Mac that answers from a table; a command missing from it fails.
    struct FakeMac(BTreeMap<&'static str, &'static str>);

    impl Mac for FakeMac {
        fn run(&self, command: &str) -> Option<String> {
            let command = command.strip_prefix(WITH_CARGO).unwrap_or(command);
            self.0.get(command).map(|out| (*out).to_owned())
        }
    }

    fn complete() -> FakeMac {
        FakeMac(BTreeMap::from([
            ("sw_vers -productVersion", "26.1\n"),
            ("xcodebuild -version", "Xcode 26.1\nBuild version 17B55\n"),
            ("xcrun --find clang", "/usr/bin/clang\n"),
            ("xcrun --sdk iphoneos --show-sdk-version", "26.1\n"),
            ("xcrun --sdk iphonesimulator --show-sdk-version", "26.1\n"),
            (
                "rustup target list --installed",
                "aarch64-apple-darwin\naarch64-apple-ios\naarch64-apple-ios-sim\n",
            ),
            (
                "df -Pk \"$HOME\"",
                "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                 /dev/disk3s5 239362496 152043776 62914560 71% /System/Volumes/Data\n",
            ),
            ("sysctl -n hw.memsize", "8589934592\n"),
        ]))
    }

    fn status(findings: &[Finding], id: &str) -> Status {
        findings
            .iter()
            .find(|f| f.id == id)
            .unwrap_or_else(|| panic!("no {id} in {findings:?}"))
            .status
    }

    #[test]
    fn a_complete_mac_is_ready_for_both_platforms() {
        for platform in [ApplePlatform::Macos, ApplePlatform::Ios] {
            let found = findings(&complete(), platform);
            assert!(
                found.iter().all(|f| f.status == Status::Ok),
                "{platform:?}: {found:#?}"
            );
        }
        let ios = findings(&complete(), ApplePlatform::Ios);
        let memory = ios.iter().find(|f| f.id == "memory").unwrap();
        assert_eq!(memory.detail, "8 GB: builds run 2 compile jobs at once");
    }

    #[test]
    fn each_missing_piece_is_reported() {
        let without = |command: &str| {
            let mut mac = complete();
            mac.0.remove(command);
            mac
        };
        let ios = |mac: &FakeMac| findings(mac, ApplePlatform::Ios);
        let macos = |mac: &FakeMac| findings(mac, ApplePlatform::Macos);

        let no_answer = ios(&without("sw_vers -productVersion"));
        assert_eq!(no_answer.len(), 1);
        assert_eq!(status(&no_answer, "mac"), Status::Missing);

        assert_eq!(
            status(&ios(&without("xcodebuild -version")), "xcode"),
            Status::Missing
        );
        // A .app needs only the command-line tools.
        assert_eq!(
            status(&macos(&without("xcodebuild -version")), "xcode"),
            Status::Warning
        );
        let mut bare = without("xcodebuild -version");
        bare.0.remove("xcrun --find clang");
        assert_eq!(status(&macos(&bare), "xcode"), Status::Missing);

        for sdk in ["iphoneos", "iphonesimulator"] {
            let command = format!("xcrun --sdk {sdk} --show-sdk-version");
            let mut mac = complete();
            mac.0.retain(|c, _| *c != command);
            assert_eq!(status(&ios(&mac), sdk), Status::Missing, "{sdk}");
        }
        assert_eq!(
            status(&ios(&without("rustup target list --installed")), "rust"),
            Status::Missing
        );
        let mut no_sim = complete();
        no_sim.0.insert(
            "rustup target list --installed",
            "aarch64-apple-darwin\naarch64-apple-ios\n",
        );
        let found = ios(&no_sim);
        assert_eq!(status(&found, "rust-targets"), Status::Missing);
        let targets = found.iter().find(|f| f.id == "rust-targets").unwrap();
        assert_eq!(
            targets.fix,
            "run `rustup target add aarch64-apple-ios-sim` on the Mac"
        );
        // The Mac build needs none of the iOS targets.
        assert_eq!(status(&macos(&no_sim), "rust-targets"), Status::Ok);

        assert_eq!(
            status(&ios(&without("df -Pk \"$HOME\"")), "disk"),
            Status::Warning
        );
        assert_eq!(
            status(&ios(&without("sysctl -n hw.memsize")), "memory"),
            Status::Warning
        );
    }

    #[test]
    fn old_software_is_reported_as_too_old() {
        let mut mac = complete();
        mac.0.insert("sw_vers -productVersion", "15.5\n");
        mac.0
            .insert("xcodebuild -version", "Xcode 16.4\nBuild version 16F6\n");
        let found = findings(&mac, ApplePlatform::Ios);
        assert_eq!(status(&found, "macos"), Status::Missing);
        assert_eq!(status(&found, "xcode"), Status::Missing);
        assert_eq!(
            status(&findings(&mac, ApplePlatform::Macos), "xcode"),
            Status::Warning
        );
    }

    #[test]
    fn jobs_follow_memory() {
        assert_eq!(jobs_for_memory(0), 1);
        assert_eq!(jobs_for_memory(4 << 30), 1);
        assert_eq!(jobs_for_memory(8 << 30), 2);
        assert_eq!(jobs_for_memory(16 << 30), 5);
    }
}

//! Which of DLSS's files are on this machine, found without being told where they are.
//!
//! Two questions, asked apart because they cost and mean different things:
//!
//! - [`installed`]: is DLSS *set up* for this executable -- are Streamline, its plugins and
//!   NVIDIA's libraries where the engine looks for them? A few file checks, so anything may ask.
//! - [`find_sdk`]: is NVIDIA's Streamline SDK *somewhere on the computer*, though nobody set
//!   `STREAMLINE_SDK`? This lists folders on every fixed drive, so it belongs to the developer's
//!   tools (`ackee doctor`, the editor, off its UI thread). A game never asks: what is on a
//!   player's disk is no business of a game's, and it could do nothing with the answer.
//!
//! Finding files changes nothing that runs. The engine goes on loading DLSS only from beside
//! the executable or `ACKEE_DLSS_DIR`, never from a folder a search turned up, and copies inside
//! other installed games are not looked for: they came under those games' licences and are not
//! this engine's to use.

use std::path::{Path, PathBuf};

pub use ackee_streamline::{Feature, is_development_build};

use ackee_streamline::CORE_FILES;

/// What [`installed`] found for this executable.
#[derive(Clone, Debug, Default)]
pub struct Installed {
    /// The folder Streamline is in, or `None` where there is none.
    pub directory: Option<PathBuf>,
    /// The features whose files are all there, beside Streamline's own.
    pub features: Vec<Feature>,
}

impl Installed {
    /// Whether every file DLSS needs is here: Streamline's own and Super Resolution's. The GPU
    /// and its driver are still Streamline's to judge.
    pub fn is_ready(&self) -> bool {
        self.has(Feature::SuperResolution)
    }

    /// Whether `feature`'s files are here.
    pub fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    /// What the files that are here add, by the names NVIDIA gives them.
    pub fn names(&self) -> Vec<&'static str> {
        [
            (Feature::SuperResolution, "Super Resolution"),
            (Feature::RayReconstruction, "Ray Reconstruction"),
            (Feature::FrameGeneration, "Frame Generation"),
            (Feature::Reflex, "Reflex"),
        ]
        .into_iter()
        .filter(|(feature, _)| self.has(*feature))
        .map(|(_, name)| name)
        .collect()
    }

    /// The files these features are, for copying: Streamline's own and each feature's, and the
    /// library Reflex uses on Vulkan where it is there. Empty where DLSS is not ready.
    pub fn files(&self) -> Vec<PathBuf> {
        let Some(directory) = self.directory.as_ref().filter(|_| self.is_ready()) else {
            return Vec::new();
        };
        let reflex = self.has(Feature::Reflex).then_some("NvLowLatencyVk.dll");
        CORE_FILES
            .into_iter()
            .chain(
                self.features
                    .iter()
                    .flat_map(|feature| feature.files())
                    .copied(),
            )
            .chain(reflex)
            .map(|name| directory.join(name))
            .filter(|file| file.is_file())
            .collect()
    }

    /// What is in `directory`.
    pub fn at(directory: &Path) -> Self {
        let here = |name: &&str| directory.join(name).is_file();
        if !CORE_FILES.iter().all(&here) {
            return Self::default();
        }
        Self {
            directory: Some(directory.to_path_buf()),
            features: Feature::ALL
                .into_iter()
                .filter(|feature| feature.files().iter().all(&here))
                .collect(),
        }
    }
}

/// The directories NVIDIA's files are looked for in, in order: `ACKEE_DLSS_DIR`, the
/// executable's directory, and -- for a test or bench binary in `target/<profile>/deps` -- the
/// profile directory above it, where `scripts/fetch-dlss.ps1` puts them.
pub fn search_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(dir) = ackee_core::cvar::text_given("r.dlss_dir") {
        directories.push(PathBuf::from(dir));
    }
    if let Some(executable) = executable_directory() {
        let profile = executable
            .file_name()
            .is_some_and(|name| name == "deps")
            .then(|| executable.parent().map(Path::to_path_buf))
            .flatten();
        directories.push(executable);
        directories.extend(profile);
    }
    directories
}

/// Which of DLSS's files this executable would use: those in the first of
/// [`search_directories`] that has the interposer, as the engine picks them.
pub fn installed() -> Installed {
    // NVIDIA's libraries for other systems are not ones the engine drives.
    if !cfg!(windows) {
        return Installed::default();
    }
    ackee_streamline::find(&search_directories())
        .map(|directory| Installed::at(&directory))
        .unwrap_or_default()
}

/// NVIDIA's Streamline SDK, found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sdk {
    /// The folder holding its `include` and `bin`: what `STREAMLINE_SDK` is set to.
    pub root: PathBuf,
    /// Whether its libraries are there. A git checkout of Streamline has none: they come with
    /// its releases.
    pub complete: bool,
    /// Its version, as `include/sl_version.h` says; zeros where it does not.
    pub version: [u32; 3],
}

impl Sdk {
    /// The SDK whose root is `root`, if that is what the folder is: Streamline's header, and the
    /// production libraries `scripts/fetch-dlss.ps1` copies.
    pub fn at(root: &Path) -> Option<Self> {
        if !root.join("include").join("sl.h").is_file() {
            return None;
        }
        let header = std::fs::read_to_string(root.join("include").join("sl_version.h"));
        let header = header.unwrap_or_default();
        let number = |part: &str| {
            let name = format!("#define SL_VERSION_{part} ");
            header
                .lines()
                .find_map(|line| line.trim().strip_prefix(&name)?.trim().parse().ok())
                .unwrap_or(0)
        };
        Some(Self {
            root: root.to_path_buf(),
            complete: Installed::at(&root.join("bin").join("x64")).is_ready(),
            version: ["MAJOR", "MINOR", "PATCH"].map(number),
        })
    }
}

/// NVIDIA's Streamline SDK on this computer: where `STREAMLINE_SDK` says, or else in the folders an SDK is
/// usually put in -- beside or above the engine, the user's own folders, Program Files, and the
/// top of each fixed drive, in any folder named after Streamline or DLSS there or one level inside a folder
/// named for SDKs or code. `None` off Windows, where the engine does not drive DLSS.
///
/// Of several in one place it is the newest. It lists folders and opens no file but an SDK's own
/// header, but on a cold hard disk that can take a second or more,
/// so a UI asks from another thread. Network and removable drives are left alone.
pub fn find_sdk() -> Option<Sdk> {
    if !cfg!(windows) {
        return None;
    }
    let named = std::env::var_os("STREAMLINE_SDK")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    find_sdk_in(named.as_deref(), &search_roots())
}

/// [`find_sdk`] over its parts. A complete SDK wins over one without its libraries.
fn find_sdk_in(named: Option<&Path>, roots: &[PathBuf]) -> Option<Sdk> {
    let mut incomplete = None;
    let found = named
        .and_then(Sdk::at)
        .into_iter()
        .chain(roots.iter().flat_map(|root| sdks_under(root)))
        .find(|sdk| {
            if !sdk.complete && incomplete.is_none() {
                incomplete = Some(sdk.clone());
            }
            sdk.complete
        });
    found.or(incomplete)
}

/// The SDKs in `root`, the newest first: in folders named after Streamline or DLSS, and in those
/// one level inside a folder that is where people keep such things.
fn sdks_under(root: &Path) -> Vec<Sdk> {
    let mut found = Vec::new();
    for (name, path) in folders(root) {
        if names_sdk(&name) {
            found.extend(sdk_at_or_inside(&path));
        } else if keeps_sdks(&name) {
            for (name, path) in folders(&path) {
                if names_sdk(&name) {
                    found.extend(sdk_at_or_inside(&path));
                }
            }
        }
    }
    found.sort_by_key(|sdk| std::cmp::Reverse(sdk.version));
    found
}

/// Whether a folder of this name (in lower case) could be the SDK's.
fn names_sdk(name: &str) -> bool {
    name.contains("streamline") || name.contains("dlss")
}

/// The SDK at `path`, or in a folder straight inside it: unpacking a zip often gives
/// `streamline-sdk-v2.14.16\streamline-sdk-v2.14.16`.
fn sdk_at_or_inside(path: &Path) -> Option<Sdk> {
    Sdk::at(path).or_else(|| folders(path).iter().find_map(|(_, inner)| Sdk::at(inner)))
}

/// Whether a folder of this name (in lower case) is one people keep SDKs or checkouts in.
fn keeps_sdks(name: &str) -> bool {
    const NAMES: [&str; 14] = [
        "code",
        "dev",
        "git",
        "github",
        "lib",
        "libs",
        "libraries",
        "projects",
        "repos",
        "source",
        "src",
        "third_party",
        "tools",
        "workspace",
    ];
    name.contains("sdk") || name.contains("nvidia") || NAMES.contains(&name)
}

/// The folders in `directory`, each with its name in lower case, in order of name. None where it
/// is absent or may not be read.
fn folders(directory: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| {
            // A link is followed, so an SDK reached through a junction counts.
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()))
        })
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            (name, entry.path())
        })
        .collect();
    folders.sort();
    folders
}

fn executable_directory() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// Where [`find_sdk`] looks, nearest first, each folder once.
fn search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(directory) = executable_directory() {
        roots.extend(directory.ancestors().map(Path::to_path_buf));
    }
    if let Some(home) = std::env::home_dir() {
        roots.extend(["Downloads", "Documents", "Desktop"].map(|name| home.join(name)));
        // Where Visual Studio puts what it clones.
        roots.push(home.join("source").join("repos"));
        roots.push(home);
    }
    roots.extend(
        ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from),
    );
    roots.extend(fixed_drives());
    let mut seen = std::collections::HashSet::new();
    roots.retain(|root| seen.insert(root.clone()));
    roots
}

/// The top folder of every drive that is part of the machine. Asking Windows what each drive is
/// comes first because merely listing a network drive that is away can stall for many seconds.
#[cfg(windows)]
fn fixed_drives() -> Vec<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    /// `DRIVE_FIXED` in `winbase.h`.
    const FIXED: u32 = 3;
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|root| {
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call, which
            // only reads it.
            unsafe { GetDriveTypeW(wide.as_ptr()) == FIXED }
        })
        .map(PathBuf::from)
        .collect()
}

#[cfg(not(windows))]
fn fixed_drives() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("ackee-dlss-files-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// An SDK at `path` inside, a release's or a git checkout's without the libraries.
        fn sdk(&self, path: &str, complete: bool) -> PathBuf {
            let root = self.0.join(path);
            std::fs::create_dir_all(root.join("include")).unwrap();
            std::fs::write(root.join("include/sl.h"), b"// header").unwrap();
            if complete {
                let libraries = root.join("bin/x64");
                std::fs::create_dir_all(&libraries).unwrap();
                put(&libraries, &CORE_FILES);
                put(&libraries, Feature::SuperResolution.files());
            }
            root
        }

        fn find(&self, named: Option<&Path>) -> Option<Sdk> {
            find_sdk_in(named, std::slice::from_ref(&self.0))
        }
    }

    fn put(directory: &Path, names: &[&str]) {
        for name in names {
            std::fs::write(directory.join(name), b"library").unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_sdk_is_found_wherever_one_is_usually_kept() {
        for path in [
            "Streamline",
            "streamline-sdk-v2.14.16/streamline-sdk-v2.14.16",
            "my-sdks/dlss",
            "NVIDIA/DLSS_SDK",
            "repos/Streamline",
        ] {
            let scratch = Scratch::new("kept");
            let root = scratch.sdk(path, true);
            let found = scratch.find(None).unwrap_or_else(|| panic!("{path}"));
            assert!(found.complete);
            // Compared as files, since the path is spelled with the folders' own names.
            assert_eq!(
                found.root.canonicalize().unwrap(),
                root.canonicalize().unwrap()
            );
        }
    }

    #[test]
    fn what_is_not_an_sdk_is_not_taken_for_one() {
        let scratch = Scratch::new("not");
        // A game's copy of the library, a folder with the name alone, and an SDK too deep in
        // folders that say nothing about it.
        std::fs::create_dir_all(scratch.0.join("dlss game")).unwrap();
        std::fs::write(scratch.0.join("dlss game/nvngx_dlss.dll"), b"a game's").unwrap();
        std::fs::create_dir_all(scratch.0.join("DLSS screenshots")).unwrap();
        scratch.sdk("holiday/photos/DLSS", true);
        assert_eq!(scratch.find(None), None);
        assert_eq!(find_sdk_in(None, &[scratch.0.join("absent")]), None);
    }

    #[test]
    fn the_sdk_named_wins_and_one_without_libraries_comes_last() {
        let scratch = Scratch::new("order");
        let checkout = scratch.sdk("streamline-a", false);
        let found = scratch.find(None).unwrap();
        assert!(!found.complete, "found, and said to lack its libraries");
        assert_eq!(found.root, checkout);

        let complete = scratch.sdk("streamline-b", true);
        assert_eq!(scratch.find(None).unwrap().root, complete);

        let named = scratch.sdk("elsewhere/anything", true);
        assert_eq!(scratch.find(Some(&named)).unwrap().root, named);
        // A STREAMLINE_SDK that names nothing any more does not hide the one that is there.
        let stale = scratch.0.join("gone");
        assert_eq!(scratch.find(Some(&stale)).unwrap().root, complete);

        // Of two complete ones the newer, whatever the folders are called.
        let newer = scratch.sdk("streamline-c", true);
        let version = "#define SL_VERSION_MAJOR 2\n#define SL_VERSION_MINOR 14\n\
                       #define SL_VERSION_PATCH 16\n";
        std::fs::write(newer.join("include/sl_version.h"), version).unwrap();
        let found = scratch.find(None).unwrap();
        assert_eq!((found.root, found.version), (newer, [2, 14, 16]));
    }

    #[test]
    fn dlss_is_ready_with_streamline_and_super_resolution() {
        let scratch = Scratch::new("ready");
        let look = || Installed::at(&scratch.0);
        put(&scratch.0, Feature::SuperResolution.files());
        assert!(!look().is_ready(), "no Streamline to run it");
        assert_eq!(look().directory, None);

        put(&scratch.0, &CORE_FILES);
        assert!(look().is_ready());
        assert_eq!(look().names(), ["Super Resolution"]);

        // A plugin without the library it loads is no feature.
        put(
            &scratch.0,
            &["sl.dlss_d.dll", "sl.dlss_g.dll", "nvngx_dlssg.dll"],
        );
        assert_eq!(look().names(), ["Super Resolution", "Frame Generation"]);
        let names: Vec<String> = look()
            .files()
            .iter()
            .filter_map(|file| Some(file.file_name()?.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(
            names,
            [
                "sl.interposer.dll",
                "sl.common.dll",
                "sl.dlss.dll",
                "nvngx_dlss.dll",
                "sl.dlss_g.dll",
                "nvngx_dlssg.dll"
            ],
            "the lone plugin is not among them"
        );

        std::fs::remove_file(scratch.0.join("nvngx_dlss.dll")).unwrap();
        assert!(!look().is_ready());
        assert!(look().files().is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn the_drive_windows_is_on_is_searched() {
        let system = std::env::var("SystemDrive").unwrap();
        let drives = fixed_drives();
        assert!(
            drives.contains(&PathBuf::from(format!("{system}\\"))),
            "{drives:?}"
        );
    }
}

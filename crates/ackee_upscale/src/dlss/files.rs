//! Which of DLSS's files are on this machine, found without being told where they are.
//!
//! Two questions, asked apart because they cost and mean different things:
//!
//! - [`installed`]: is DLSS *set up* for this executable -- the `ackee_ngx` shim where
//!   [`super::library`] looks for it, and NVIDIA's libraries where NGX looks for them? A few
//!   file checks and the shim's own load, so anything may ask.
//! - [`find_sdk`]: is NVIDIA's DLSS SDK *somewhere on the computer*, though nobody set
//!   `DLSS_SDK`? This lists folders on every fixed drive, so it belongs to the developer's
//!   tools (`ackee doctor`, the editor, off its UI thread). A game never asks: what is on a
//!   player's disk is no business of a game's, and it could do nothing with the answer.
//!
//! Finding files changes nothing that runs. The engine goes on loading DLSS only from beside
//! the executable or `ACKEE_DLSS_DIR`, never from a folder a search turned up, and copies of
//! `nvngx_dlss.dll` inside other installed games are not looked for: they came under those
//! games' licences and are not this engine's to use.

use std::path::{Path, PathBuf};

use crate::UpscaleError;

/// NVIDIA's Super Resolution and DLAA library, which DLSS cannot run without.
pub const SUPER_RESOLUTION: &str = "nvngx_dlss.dll";
/// NVIDIA's Ray Reconstruction library.
pub const RAY_RECONSTRUCTION: &str = "nvngx_dlssd.dll";
/// NVIDIA's Frame Generation library.
pub const FRAME_GENERATION: &str = "nvngx_dlssg.dll";

/// What [`installed`] found for this executable.
#[derive(Clone, Debug)]
pub struct Installed {
    /// The `ackee_ngx` shim that loads, or why there is none.
    pub shim: Result<PathBuf, UpscaleError>,
    /// [`SUPER_RESOLUTION`], where NGX would find it.
    pub super_resolution: Option<PathBuf>,
    /// [`RAY_RECONSTRUCTION`], where NGX would find it.
    pub ray_reconstruction: Option<PathBuf>,
    /// [`FRAME_GENERATION`], where NGX would find it.
    pub frame_generation: Option<PathBuf>,
}

impl Installed {
    /// Whether every file DLSS needs is here: the shim and NVIDIA's Super Resolution library.
    /// The GPU and its driver are still NGX's to judge.
    pub fn is_ready(&self) -> bool {
        self.shim.is_ok() && self.super_resolution.is_some()
    }

    /// What the NVIDIA libraries that are here add, by the names NVIDIA gives them.
    pub fn features(&self) -> Vec<&'static str> {
        [
            (&self.super_resolution, "Super Resolution"),
            (&self.ray_reconstruction, "Ray Reconstruction"),
            (&self.frame_generation, "Frame Generation"),
        ]
        .into_iter()
        .filter(|(library, _)| library.is_some())
        .map(|(_, name)| name)
        .collect()
    }

    fn look(shim: Result<PathBuf, UpscaleError>, directories: &[PathBuf]) -> Self {
        let find = |name: &str| {
            directories
                .iter()
                .map(|directory| directory.join(name))
                .find(|path| path.is_file())
        };
        Self {
            shim,
            super_resolution: find(SUPER_RESOLUTION),
            ray_reconstruction: find(RAY_RECONSTRUCTION),
            frame_generation: find(FRAME_GENERATION),
        }
    }
}

/// Which of DLSS's files this executable would use: the shim, loaded to know that it was built
/// with the SDK, and NVIDIA's libraries beside the shim or the executable, which are the two
/// places NGX looks. Without a shim they are looked for where the shim would have been.
pub fn installed() -> Installed {
    let shim = super::library();
    #[cfg(windows)]
    let directories = match &shim {
        Ok(path) => path
            .parent()
            .map(Path::to_path_buf)
            .into_iter()
            .chain(executable_directory())
            .collect(),
        Err(_) => super::shim::search_directories(),
    };
    // NVIDIA's libraries for other systems are not ones the engine drives.
    #[cfg(not(windows))]
    let directories = Vec::new();
    Installed::look(shim, &directories)
}

/// NVIDIA's DLSS SDK, found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sdk {
    /// The folder holding its `include` and `lib`: what `DLSS_SDK` is set to.
    pub root: PathBuf,
    /// Whether its libraries are the libraries. A clone made without git LFS has pointer files
    /// of a few hundred bytes in their place, until `git lfs pull` is run in it.
    pub complete: bool,
}

impl Sdk {
    /// The SDK whose root is `root`, if that is what the folder is: the header and the import
    /// library `ackee_ngx` is built with, and the production Super Resolution library.
    pub fn at(root: &Path) -> Option<Self> {
        /// Both libraries are megabytes; an LFS pointer is under two hundred bytes.
        const SMALLEST: u64 = 1 << 20;
        let libraries = root.join("lib").join("Windows_x86_64");
        let size = |path: PathBuf| {
            std::fs::metadata(path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|file| file.len())
        };
        size(root.join("include").join("nvsdk_ngx_helpers.h"))?;
        let import = size(libraries.join("x64").join("nvsdk_ngx_d.lib"))?;
        let model = size(libraries.join("rel").join(SUPER_RESOLUTION))?;
        Some(Self {
            root: root.to_path_buf(),
            complete: import >= SMALLEST && model >= SMALLEST,
        })
    }
}

/// NVIDIA's DLSS SDK on this computer: where `DLSS_SDK` says, or else in the folders an SDK is
/// usually put in -- beside or above the engine, the user's own folders, Program Files, and the
/// top of each fixed drive, in any folder named after DLSS there or one level inside a folder
/// named for SDKs or code. `None` off Windows, where the engine does not drive DLSS.
///
/// It lists folders and opens no files, but on a cold hard disk that can take a second or more,
/// so a UI asks from another thread. Network and removable drives are left alone.
pub fn find_sdk() -> Option<Sdk> {
    if !cfg!(windows) {
        return None;
    }
    let named = std::env::var_os("DLSS_SDK")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    find_sdk_in(named.as_deref(), &search_roots())
}

/// [`find_sdk`] over its parts. A complete SDK wins over one whose libraries were not pulled.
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

/// The SDKs in `root`: in folders named after DLSS, and in those one level inside a folder that
/// is where people keep such things.
fn sdks_under(root: &Path) -> Vec<Sdk> {
    let mut found = Vec::new();
    for (name, path) in folders(root) {
        if name.contains("dlss") {
            found.extend(sdk_at_or_inside(&path));
        } else if keeps_sdks(&name) {
            for (name, path) in folders(&path) {
                if name.contains("dlss") {
                    found.extend(sdk_at_or_inside(&path));
                }
            }
        }
    }
    found
}

/// The SDK at `path`, or in a folder straight inside it: unpacking GitHub's zip of the SDK
/// gives `DLSS-main\DLSS-main`.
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

        /// An SDK at `path` inside, its libraries real in size or LFS pointers.
        fn sdk(&self, path: &str, complete: bool) -> PathBuf {
            let root = self.0.join(path);
            let libraries = root.join("lib/Windows_x86_64");
            for directory in [
                root.join("include"),
                libraries.join("x64"),
                libraries.join("rel"),
            ] {
                std::fs::create_dir_all(directory).unwrap();
            }
            std::fs::write(root.join("include/nvsdk_ngx_helpers.h"), b"// header").unwrap();
            for library in ["x64/nvsdk_ngx_d.lib", "rel/nvngx_dlss.dll"] {
                let file = std::fs::File::create(libraries.join(library)).unwrap();
                file.set_len(if complete { 2 << 20 } else { 130 }).unwrap();
            }
            root
        }

        fn find(&self, named: Option<&Path>) -> Option<Sdk> {
            find_sdk_in(named, std::slice::from_ref(&self.0))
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
            "DLSS",
            "nvidia-dlss-310.9",
            "DLSS-main/DLSS-main",
            "my-sdks/dlss",
            "NVIDIA/DLSS_SDK",
            "repos/DLSS",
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
    fn the_sdk_named_wins_and_one_never_pulled_comes_last() {
        let scratch = Scratch::new("order");
        let pointers = scratch.sdk("dlss-a", false);
        let found = scratch.find(None).unwrap();
        assert!(!found.complete, "found, and said to need git lfs pull");
        assert_eq!(found.root, pointers);

        let complete = scratch.sdk("dlss-b", true);
        assert_eq!(scratch.find(None).unwrap().root, complete);

        let named = scratch.sdk("elsewhere/anything", true);
        assert_eq!(scratch.find(Some(&named)).unwrap().root, named);
        // A DLSS_SDK that names nothing any more does not hide the one that is there.
        let stale = scratch.0.join("gone");
        assert_eq!(scratch.find(Some(&stale)).unwrap().root, complete);
    }

    #[test]
    fn dlss_is_ready_with_the_shim_and_super_resolution() {
        let scratch = Scratch::new("ready");
        let directories = [scratch.0.clone()];
        let shim = || Ok(scratch.0.join("ackee_ngx.dll"));
        let absent = || Err(UpscaleError::Unavailable("no shim".into()));

        let found = Installed::look(shim(), &directories);
        assert!(!found.is_ready() && found.features().is_empty());

        std::fs::write(scratch.0.join(RAY_RECONSTRUCTION), b"rr").unwrap();
        assert!(!Installed::look(shim(), &directories).is_ready());

        std::fs::write(scratch.0.join(SUPER_RESOLUTION), b"sr").unwrap();
        let found = Installed::look(shim(), &directories);
        assert!(found.is_ready());
        assert_eq!(found.features(), ["Super Resolution", "Ray Reconstruction"]);
        assert!(!Installed::look(absent(), &directories).is_ready());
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

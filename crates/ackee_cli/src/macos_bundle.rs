//! `ackee package` on macOS (Phase 11): the package's game wrapped in an app bundle, which is
//! what Finder opens, the Dock shows and Gatekeeper checks.
//!
//! ```text
//! dist/blaster_rust/
//!   blaster_rust.app/Contents/
//!     Info.plist             the bundle's name, id, version and icon (see [`info_plist`])
//!     MacOS/blaster_rust     the player, renamed after the project
//!     MacOS/blaster_rust_server   with --server: the dedicated server
//!     MacOS/libackee_steam.dylib, libsteam_api.dylib   for a game with `[platform]
//!                            steam_app_id`, where this installation has them
//!     Frameworks/libblaster_rust.dylib   the gameplay module (none with --static)
//!     Resources/game.toml    how the player starts the game; its modules are
//!                            `../Frameworks/...`, since they are relative to it
//!     Resources/server.toml  with --server
//!     Resources/blaster_rust.ackpak, graphs/, THIRD-PARTY-NOTICES.txt, the chunks
//!     Resources/blaster_rust.icns   from `[package] icon`, when the project has one
//!   patch/                   with --patch: its pack and game.toml go in Contents/Resources
//! ```
//!
//! The player and server find their game file in `Contents/Resources` when they run from
//! `Contents/MacOS` (`ackee_project::game_file::beside_executable`). Everything that is code is
//! under `MacOS` or `Frameworks` and everything else under `Resources`, which is the layout
//! `codesign` seals.
//!
//! The bundle is signed last ([`sign`]): ad hoc (`codesign -s -`) by default, which is what
//! Apple silicon needs to run it on the machine that built it, or with `--sign <identity>`
//! (and `--entitlements <file>`) with a Developer ID and the hardened runtime, ready for
//! `xcrun notarytool submit` (see the book's packaging chapter).

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_project::Project;
use ackee_project::game_file::{GAME_FILE, GameFile, SERVER_FILE};

/// The oldest macOS a packaged game says it runs on: the first with Apple silicon, the only
/// Macs packages are built for (there is no Intel or universal build).
pub const MINIMUM_SYSTEM_VERSION: &str = "11.0";

/// The bundle's folders.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// `<name>.app`.
    pub app: PathBuf,
    /// `Contents/MacOS`: the executables.
    pub macos: PathBuf,
    /// `Contents/Frameworks`: the gameplay module.
    pub frameworks: PathBuf,
    /// `Contents/Resources`: everything that is not code, `game.toml` among it.
    pub resources: PathBuf,
}

impl Bundle {
    pub fn at(app: PathBuf) -> Self {
        let contents = app.join("Contents");
        Self {
            macos: contents.join("MacOS"),
            frameworks: contents.join("Frameworks"),
            resources: contents.join("Resources"),
            app,
        }
    }
}

/// Where a package's `game.toml` is: in the folder, or in the `Contents/Resources` of the one
/// app bundle the folder holds.
pub fn config_dir(package: &Path) -> PathBuf {
    if package.join(GAME_FILE).is_file() {
        return package.to_owned();
    }
    let bundles: Vec<PathBuf> = std::fs::read_dir(package)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
        .collect();
    match bundles.as_slice() {
        [app] => Bundle::at(app.clone()).resources,
        _ => package.to_owned(),
    }
}

/// What [`wrap`] moved, at their places in the bundle.
#[derive(Debug, Clone)]
pub struct Wrapped {
    pub bundle: Bundle,
    pub executable: PathBuf,
    pub pack: PathBuf,
    pub chunks: Vec<PathBuf>,
    /// The `.icns` made from `[package] icon`.
    pub icon: Option<PathBuf>,
}

/// Moves the package assembled in `out` into `out/<name>.app`: the executable into
/// `Contents/MacOS`, the modules `game.toml` lists into `Contents/Frameworks` (rewriting their
/// paths, and those of `patch/game.toml`), and everything else but `patch/` into
/// `Contents/Resources`. Writes `Info.plist` and the icon. Signing waits for [`sign`], since
/// `--server` adds to the bundle afterwards.
pub fn wrap(
    project: &Project,
    out: &Path,
    executable: &Path,
    pack: &Path,
    chunks: &[PathBuf],
) -> Result<Wrapped, String> {
    let name = &project.manifest.project.name;
    let bundle = Bundle::at(out.join(format!("{name}.app")));
    let _ = std::fs::remove_dir_all(&bundle.app);
    for dir in [&bundle.macos, &bundle.frameworks, &bundle.resources] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
    }

    let config_path = out.join(GAME_FILE);
    let mut config = GameFile::load(&config_path)?;
    let bundled_executable = bundle.macos.join(name);
    rename(executable, &bundled_executable)?;
    for module in &mut config.game.modules {
        let file = Path::new(module.as_str())
            .file_name()
            .ok_or_else(|| format!("the module `{module}` has no file name"))?
            .to_owned();
        rename(&out.join(&*module), &bundle.frameworks.join(&file))?;
        *module = format!("../Frameworks/{}", file.to_string_lossy());
    }
    std::fs::write(&config_path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", config_path.display()))?;
    // The patch is shipped over an installed bundle, so it names the modules the same way.
    let patch_config = out.join("patch").join(GAME_FILE);
    if patch_config.is_file() {
        let mut patched = GameFile::load(&patch_config)?;
        patched.game.modules.clone_from(&config.game.modules);
        std::fs::write(&patch_config, patched.to_toml())
            .map_err(|e| format!("cannot write `{}`: {e}", patch_config.display()))?;
    }

    // Everything else that was packaged is the game's resources.
    let entries =
        std::fs::read_dir(out).map_err(|e| format!("cannot read `{}`: {e}", out.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path == bundle.app || entry.file_name() == "patch" {
            continue;
        }
        // Libraries the player loads from beside itself (Steam's shim and Valve's library) go
        // with it into `MacOS`; everything else is a resource.
        let library = path.extension().is_some_and(|ext| ext == "dylib");
        let dir = if library {
            &bundle.macos
        } else {
            &bundle.resources
        };
        rename(&path, &dir.join(entry.file_name()))?;
    }

    let icon = match &project.manifest.package.icon {
        Some(icon) => {
            let file = bundle.resources.join(format!("{name}.icns"));
            write_icns(&project.dir.join(icon), &file)?;
            Some(file)
        }
        None => None,
    };
    let plist = info_plist(project, &config, icon.is_some());
    let plist_path = bundle.app.join("Contents").join("Info.plist");
    std::fs::write(&plist_path, plist)
        .map_err(|e| format!("cannot write `{}`: {e}", plist_path.display()))?;
    // Finder reads the bundle's type from here as well as from the plist.
    let pkg_info = bundle.app.join("Contents").join("PkgInfo");
    std::fs::write(&pkg_info, "APPL????")
        .map_err(|e| format!("cannot write `{}`: {e}", pkg_info.display()))?;

    let moved = |path: &Path| -> PathBuf {
        bundle
            .resources
            .join(path.file_name().expect("a packaged file has a name"))
    };
    Ok(Wrapped {
        executable: bundled_executable,
        pack: moved(pack),
        chunks: chunks.iter().map(|chunk| moved(chunk)).collect(),
        icon,
        bundle,
    })
}

/// Adds the dedicated server to the bundle: the executable beside the player and `server.toml`
/// in `Contents/Resources`, where [`ackee_project::game_file::beside_executable`] looks.
pub fn server_paths(bundle: &Bundle, name: &str) -> (PathBuf, PathBuf) {
    (
        bundle.macos.join(format!("{name}_server")),
        bundle.resources.join(SERVER_FILE),
    )
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| {
        format!(
            "cannot move `{}` to `{}`: {e}",
            from.display(),
            to.display()
        )
    })
}

/// The bundle id `[package] bundle_id` gives, or one made from the project's name. Apple allows
/// letters, digits, hyphens and dots in one, so underscores become hyphens.
pub fn bundle_id(project: &Project) -> String {
    project
        .manifest
        .package
        .bundle_id
        .clone()
        .unwrap_or_else(|| {
            format!(
                "games.ackee.{}",
                project.manifest.project.name.replace('_', "-")
            )
        })
}

/// The bundle's `Info.plist`: what Finder, the Dock and Launch Services read about the game.
pub fn info_plist(project: &Project, config: &GameFile, has_icon: bool) -> String {
    let name = &project.manifest.project.name;
    let version = project
        .manifest
        .package
        .version
        .as_deref()
        .unwrap_or("1.0.0");
    let mut entries = vec![
        ("CFBundleDevelopmentRegion", Value::String("en")),
        ("CFBundleDisplayName", Value::String(config.title())),
        ("CFBundleExecutable", Value::String(name)),
        ("CFBundleIdentifier", Value::Owned(bundle_id(project))),
        ("CFBundleInfoDictionaryVersion", Value::String("6.0")),
        ("CFBundleName", Value::String(config.title())),
        ("CFBundlePackageType", Value::String("APPL")),
        ("CFBundleShortVersionString", Value::String(version)),
        ("CFBundleVersion", Value::String(version)),
        (
            "LSApplicationCategoryType",
            Value::String("public.app-category.games"),
        ),
        (
            "LSMinimumSystemVersion",
            Value::String(MINIMUM_SYSTEM_VERSION),
        ),
        // The player draws at the display's own resolution (its surface is the window's
        // physical size), so a Retina display gets every pixel.
        ("NSHighResolutionCapable", Value::Bool(true)),
        // A Mac with two GPUs may stay on the integrated one; wgpu asks for the one it wants.
        ("NSSupportsAutomaticGraphicsSwitching", Value::Bool(true)),
    ];
    if has_icon {
        entries.push(("CFBundleIconFile", Value::String(name)));
    }
    entries.sort_by_key(|(key, _)| *key);
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in entries {
        plist.push_str(&format!("\t<key>{key}</key>\n"));
        match value {
            Value::String(text) => {
                plist.push_str(&format!("\t<string>{}</string>\n", escape(text)))
            }
            Value::Owned(text) => {
                plist.push_str(&format!("\t<string>{}</string>\n", escape(&text)))
            }
            Value::Bool(true) => plist.push_str("\t<true/>\n"),
            Value::Bool(false) => plist.push_str("\t<false/>\n"),
        }
    }
    plist.push_str("</dict>\n</plist>\n");
    plist
}

enum Value<'a> {
    String(&'a str),
    Owned(String),
    Bool(bool),
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The `.icns` types that hold a PNG of each size, in pixels.
const ICNS_TYPES: [(u32, &[u8; 4]); 7] = [
    (16, b"icp4"),
    (32, b"icp5"),
    (64, b"icp6"),
    (128, b"ic07"),
    (256, b"ic08"),
    (512, b"ic09"),
    (1024, b"ic10"),
];

/// Writes the `.icns` for `[package] icon`: every PNG image of an `.ico` whose size `.icns`
/// has a slot for, or a `.png` of such a size. `.icns` files have held PNGs since OS X 10.7, so
/// the images go in as they are.
pub fn write_icns(icon: &Path, out: &Path) -> Result<(), String> {
    let bytes = std::fs::read(icon).map_err(|e| {
        format!(
            "cannot read [package] icon `{}` (it is relative to ackee.toml): {e}",
            icon.display()
        )
    })?;
    let pngs: Vec<Vec<u8>> = if bytes.starts_with(PNG_SIGNATURE) {
        vec![bytes]
    } else {
        crate::icon::parse_ico(&bytes)?
            .into_iter()
            .map(|image| image.data)
            .filter(|data| data.starts_with(PNG_SIGNATURE))
            .collect()
    };
    let icns = icns(&pngs).ok_or_else(|| {
        format!(
            "[package] icon `{}` has no PNG image of a size macOS icons have \
             (16, 32, 64, 128, 256, 512 or 1024 pixels square)",
            icon.display()
        )
    })?;
    std::fs::write(out, icns).map_err(|e| format!("cannot write `{}`: {e}", out.display()))
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A PNG's width and height, from its header.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if !png.starts_with(PNG_SIGNATURE) || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let at = |i: usize| Some(u32::from_be_bytes(png.get(i..i + 4)?.try_into().ok()?));
    Some((at(16)?, at(20)?))
}

/// An `.icns` holding each of `pngs` that is square and of a size it has a type for, one of
/// each size; `None` when none is.
pub fn icns(pngs: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut chosen: Vec<(&[u8; 4], &[u8])> = Vec::new();
    for &(size, kind) in &ICNS_TYPES {
        if let Some(png) = pngs.iter().find(|png| png_size(png) == Some((size, size))) {
            chosen.push((kind, png));
        }
    }
    if chosen.is_empty() {
        return None;
    }
    let length = 8 + chosen.iter().map(|(_, png)| 8 + png.len()).sum::<usize>();
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&u32::try_from(length).ok()?.to_be_bytes());
    for (kind, png) in chosen {
        out.extend_from_slice(kind);
        out.extend_from_slice(&u32::try_from(8 + png.len()).ok()?.to_be_bytes());
        out.extend_from_slice(png);
    }
    Some(out)
}

/// How [`sign`] signs the bundle.
#[derive(Debug, Clone, Default)]
pub struct Signing {
    /// `--sign`: a signing identity (`Developer ID Application: ...`, or its hash). Without
    /// one the bundle is signed ad hoc.
    pub identity: Option<String>,
    /// `--entitlements`: a plist of the entitlements to sign with.
    pub entitlements: Option<PathBuf>,
}

/// Signs the bundle's code inside out, as `codesign` wants: each module and executable, then the
/// bundle, which seals its resources. A Developer ID signature gets the hardened runtime and a
/// secure timestamp, which notarization requires; an ad hoc one runs only on this machine.
pub fn sign(bundle: &Bundle, signing: &Signing) -> Result<(), String> {
    let mut code: Vec<PathBuf> = Vec::new();
    for dir in [&bundle.frameworks, &bundle.macos] {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        entries.sort();
        code.extend(entries);
    }
    code.push(bundle.app.clone());
    for path in &code {
        let mut command = Command::new("codesign");
        command.arg("--force");
        match &signing.identity {
            Some(identity) => {
                command.args(["--sign", identity, "--options", "runtime", "--timestamp"]);
                if let Some(entitlements) = &signing.entitlements {
                    command.arg("--entitlements").arg(entitlements);
                }
            }
            None => {
                command.args(["--sign", "-"]);
            }
        }
        command.arg(path);
        let output = command.output().map_err(|e| {
            format!("cannot run `codesign` (it comes with Xcode's command line tools): {e}")
        })?;
        if !output.status.success() {
            return Err(format!(
                "codesign failed on `{}`: {}",
                path.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(size: u32) -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&size.to_be_bytes());
        png.extend_from_slice(&size.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png
    }

    #[test]
    fn icns_holds_the_sizes_it_has_types_for() {
        let icns = icns(&[png(256), png(48), png(32), png(256)]).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
        // 32 first, then one 256; the 48 has no slot and the second 256 is not repeated.
        assert_eq!(&icns[8..12], b"icp5");
        let first = u32::from_be_bytes(icns[12..16].try_into().unwrap()) as usize;
        assert_eq!(&icns[8 + first..12 + first], b"ic08");
        assert_eq!(icns.len(), 8 + 2 * (8 + png(32).len()));
        assert!(icns_none_for_odd_sizes());
    }

    fn icns_none_for_odd_sizes() -> bool {
        icns(&[png(48), png(100)]).is_none()
    }

    #[test]
    fn plist_escapes_text() {
        assert_eq!(escape("Tom & Jerry <3>"), "Tom &amp; Jerry &lt;3&gt;");
    }
}

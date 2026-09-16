//! `ackee package --target macos`: the packaged game wrapped in a `.app` bundle.
//!
//! ```text
//! dist/blaster_cpp/Blaster.app/
//!   Contents/Info.plist        identifier, version, icon, minimum macOS
//!   Contents/PkgInfo           "APPL????", which the Finder still reads
//!   Contents/MacOS/blaster_cpp the player
//!   Contents/Resources/        game.toml, the pack, graph modules, the module library,
//!                              AppIcon.icns
//! ```
//!
//! Everything but the executable lives in `Resources`, including the gameplay module: the
//! player resolves `game.toml`'s paths relative to `game.toml` itself, so the config and what
//! it names stay together, and a bundled player finds `../Resources/game.toml` from
//! `Contents/MacOS` (see `ackee_project::launcher::bundle_launcher_path`).
//!
//! `--sign <identity>` signs the finished bundle with the hardened runtime, which is what
//! notarization requires; shipped games link their module in (`--static`), so the hardened
//! runtime needs no library-validation exception. Notarization itself is a separate step with
//! the developer's own credentials:
//!
//! ```text
//! ditto -c -k --keepParent Blaster.app Blaster.zip
//! xcrun notarytool submit Blaster.zip --apple-id <id> --team-id <team> --password <app-password> --wait
//! xcrun stapler staple Blaster.app
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_project::Project;

use crate::package::Packaged;

/// How to build the bundle.
#[derive(Debug, Default, Clone)]
pub struct BundleOptions {
    /// A codesigning identity, or `-` for an ad-hoc signature.
    pub sign: Option<String>,
    /// An entitlements plist for the signature.
    pub entitlements: Option<PathBuf>,
}

/// Wraps a package in `<Display Name>.app`, next to where it was assembled, and returns the
/// bundle. The package's own files are moved into it, so nothing is left beside the bundle.
pub fn bundle(
    project: &Project,
    packaged: &Packaged,
    options: &BundleOptions,
) -> Result<PathBuf, String> {
    let name = &project.manifest.project.name;
    let settings = &project.manifest.macos;
    let display_name = project.window_title();

    let app = packaged.dir.join(format!("{display_name}.app"));
    if app.exists() {
        std::fs::remove_dir_all(&app)
            .map_err(|e| format!("cannot clear `{}`: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&macos_dir, &resources] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
    }

    // The executable, then everything else the package holds.
    move_file(&packaged.executable, &macos_dir.join(name))?;
    for entry in read_dir_sorted(&packaged.dir)? {
        let from = entry.path();
        if from == app {
            continue;
        }
        let to = resources.join(entry.file_name());
        if from.is_dir() {
            move_dir(&from, &to)?;
        } else {
            move_file(&from, &to)?;
        }
    }

    let icon = icon_source(project)?;
    write(
        &resources.join("AppIcon.icns"),
        &icns(&icon)
            .map_err(|e| format!("cannot build the app icon from `{}`: {e}", icon.display()))?,
    )?;
    write(
        &contents.join("Info.plist"),
        info_plist(
            name,
            &display_name,
            &settings.bundle_id(name),
            &settings.version,
            &settings.category,
            &settings.minimum_system_version,
        )
        .as_bytes(),
    )?;
    // Ancient, still expected: an eight-byte type and creator code.
    write(&contents.join("PkgInfo"), b"APPL????")?;

    if let Some(identity) = &options.sign {
        check_library_validation(&resources, options.entitlements.as_deref())?;
        sign(&app, identity, options.entitlements.as_deref())?;
    }
    Ok(app)
}

/// The entitlement that lets a hardened process load libraries signed by someone else.
const DISABLE_LIBRARY_VALIDATION: &str = "com.apple.security.cs.disable-library-validation";

/// Refuses to sign a game that loads its gameplay module as a library.
///
/// Signing turns on the hardened runtime, which notarization requires, and the hardened runtime
/// validates libraries: a process may only load code signed by the same team. A gameplay module
/// is signed separately (ad hoc, or by the same developer but as a loose library), so the load
/// fails at startup with "different Team IDs" -- after shipping, not while packaging. Linking
/// the module into the player avoids the question entirely, which is what `--static` is for.
///
/// A project that must ship a loadable module can grant the entitlement that turns library
/// validation off; this accepts an entitlements file that does.
fn check_library_validation(resources: &Path, entitlements: Option<&Path>) -> Result<(), String> {
    let libraries = nested_code(resources)?;
    if libraries.is_empty() {
        return Ok(());
    }
    if let Some(path) = entitlements {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        if text.contains(DISABLE_LIBRARY_VALIDATION) {
            return Ok(());
        }
    }
    let names: Vec<_> = libraries
        .iter()
        .filter_map(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    Err(format!(
        "signing turns on the hardened runtime, which refuses to load a gameplay module signed \
         separately ({}): package with --static so the module is linked into the player, or pass \
         --entitlements with `{DISABLE_LIBRARY_VALIDATION}`",
        names.join(", ")
    ))
}

/// Signs the bundle with the hardened runtime and a secure timestamp, as notarization needs.
///
/// Nested code is signed first and the bundle last, which is what Apple asks for; `--deep` is
/// only meant for checking a signature, and re-signs inner code with the outer entitlements.
fn sign(app: &Path, identity: &str, entitlements: Option<&Path>) -> Result<(), String> {
    for library in nested_code(&app.join("Contents/Resources"))? {
        // Entitlements belong to the executable, not to the libraries it loads.
        sign_one(&library, identity, None)?;
    }
    sign_one(app, identity, entitlements)
}

fn sign_one(path: &Path, identity: &str, entitlements: Option<&Path>) -> Result<(), String> {
    let mut command = Command::new("codesign");
    command.args([
        "--force",
        "--options",
        "runtime",
        "--timestamp",
        "--sign",
        identity,
    ]);
    if let Some(entitlements) = entitlements {
        command.arg("--entitlements").arg(entitlements);
    }
    let output = command.arg(path).output().map_err(|e| {
        format!("cannot run codesign: {e} (it comes with the Xcode command-line tools)")
    })?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "codesign failed on `{}` ({}): {}",
        path.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// The dynamic libraries in the bundle, which have to carry their own signature. A game
/// packaged with `--static` has none.
fn nested_code(resources: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(read_dir_sorted(resources)?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "dylib"))
        .collect())
}

/// Merges per-architecture builds of the same executable into one universal binary, in place.
pub fn lipo(inputs: &[PathBuf], out: &Path) -> Result<(), String> {
    let output = Command::new("lipo")
        .arg("-create")
        .args(inputs)
        .arg("-output")
        .arg(out)
        .output()
        .map_err(|e| {
            format!("cannot run lipo: {e} (it comes with the Xcode command-line tools)")
        })?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "lipo failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// The PNG the icon is built from: the project's `[macos] icon`, or the Ackee mark.
fn icon_source(project: &Project) -> Result<PathBuf, String> {
    match &project.manifest.macos.icon {
        Some(icon) => {
            let path = project.dir.join(icon);
            if path.is_file() {
                Ok(path)
            } else {
                Err(format!(
                    "`[macos] icon` names `{}`, which does not exist",
                    path.display()
                ))
            }
        }
        None => {
            Ok(crate::paths::engine_root()?.join("docs/branding/png/ackee-engine-icon-1024.png"))
        }
    }
}

/// The icon sizes an `.icns` holds, as (type code, pixels). The `ic07`-and-later types take a
/// PNG as it is, so this needs no Apple tooling and works when packaging from another platform.
const ICNS_ENTRIES: [(&[u8; 4], u32); 6] = [
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic12", 64),
    (b"ic13", 256),
];

/// Builds an `.icns` from a square PNG, resampling it to each size the format wants.
fn icns(source: &Path) -> Result<Vec<u8>, String> {
    let image = image::open(source).map_err(|e| e.to_string())?.into_rgba8();
    let mut body = Vec::new();
    for (kind, size) in ICNS_ENTRIES {
        let scaled = image::imageops::resize(&image, size, size, image::imageops::Lanczos3);
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            scaled.as_raw(),
            size,
            size,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
        body.extend_from_slice(kind);
        body.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut icns = Vec::with_capacity(body.len() + 8);
    icns.extend_from_slice(b"icns");
    icns.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    icns.extend_from_slice(&body);
    Ok(icns)
}

fn info_plist(
    executable: &str,
    display_name: &str,
    bundle_id: &str,
    version: &str,
    category: &str,
    minimum_system_version: &str,
) -> String {
    let entries = [
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleName", display_name),
        ("CFBundleDisplayName", display_name),
        ("CFBundleExecutable", executable),
        ("CFBundleIdentifier", bundle_id),
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", version),
        ("CFBundleIconFile", "AppIcon"),
        ("LSApplicationCategoryType", category),
        ("LSMinimumSystemVersion", minimum_system_version),
    ];
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in entries {
        plist.push_str(&format!(
            "\t<key>{key}</key>\n\t<string>{}</string>\n",
            escape(value)
        ));
    }
    // Without this a Retina Mac scales the window up from a 1x backing store.
    plist.push_str("\t<key>NSHighResolutionCapable</key>\n\t<true/>\n");
    plist.push_str("\t<key>NSSupportsAutomaticGraphicsSwitching</key>\n\t<true/>\n");
    plist.push_str("</dict>\n</plist>\n");
    plist
}

/// XML-escapes a plist string value.
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<std::fs::DirEntry>, String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    Ok(entries)
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| {
        format!(
            "cannot move `{}` to `{}`: {e}",
            from.display(),
            to.display()
        )
    })
}

fn move_dir(from: &Path, to: &Path) -> Result<(), String> {
    move_file(from, to)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

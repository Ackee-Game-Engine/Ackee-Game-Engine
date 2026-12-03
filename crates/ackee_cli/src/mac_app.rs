//! `ackee package --target macos` (Phase 100A3): the Phase 5 package layout wrapped in a
//! macOS application bundle.
//!
//! ```text
//! Blaster.app/Contents/
//!   Info.plist
//!   MacOS/blaster            the player, with the game's modules linked in
//!   MacOS/*.dylib            libraries the player loads from beside itself
//!   Resources/game.toml      found by the player through `packaged_game_file`
//!   Resources/blaster.ackpak
//!   Resources/blaster.icns   from `[package] icon`
//! ```
//!
//! Shipped builds link their modules statically (Phase 6), so the hardened runtime needs no
//! library-validation exception. Without `--sign` the bundle is signed ad hoc, which Apple
//! silicon needs before it runs anything; with `--sign <identity>` it is signed for the
//! hardened runtime with a timestamp, ready for `notarytool` (see the book's macOS chapter).

use std::path::{Path, PathBuf};

use crate::icon::IconImage;

/// What the bundle's `Info.plist` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    /// The executable's file name in `Contents/MacOS`.
    pub executable: String,
    /// What Finder and the menu bar show.
    pub display_name: String,
    pub bundle_id: String,
    pub version: String,
    pub build: String,
    pub category: String,
    /// `LSMinimumSystemVersion`.
    pub minimum: String,
    /// The `.icns` file name in `Contents/Resources`, if the game has an icon.
    pub icon: Option<String>,
}

impl BundleInfo {
    /// The bundle's description from `ackee.toml`, with the defaults `[macos]` documents.
    pub fn of(project: &ackee_project::Project, executable: &str, icon: Option<String>) -> Self {
        let manifest = &project.manifest;
        let name = &manifest.project.name;
        let macos = &manifest.macos;
        Self {
            executable: executable.to_owned(),
            display_name: manifest
                .project
                .title
                .clone()
                .unwrap_or_else(|| name.clone()),
            bundle_id: macos
                .bundle_id
                .clone()
                .unwrap_or_else(|| format!("com.example.{}", bundle_id_part(name))),
            version: macos.version.clone().unwrap_or_else(|| "1.0".into()),
            build: macos.build.clone().unwrap_or_else(|| "1".into()),
            category: macos
                .category
                .clone()
                .unwrap_or_else(|| "public.app-category.games".into()),
            minimum: ackee_project::MACOS_MINIMUM.into(),
            icon,
        }
    }

    /// Whether the bundle id is the placeholder, which no store or notarization accepts.
    pub fn has_placeholder_id(&self) -> bool {
        self.bundle_id.starts_with("com.example.")
    }
}

/// A project name as a bundle id part: letters, digits, `-` and `.` only.
pub(crate) fn bundle_id_part(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The bundle's `Info.plist`.
pub fn info_plist(info: &BundleInfo) -> String {
    let mut keys: Vec<(&str, String)> = vec![
        ("CFBundleDevelopmentRegion", "en".into()),
        ("CFBundleDisplayName", info.display_name.clone()),
        ("CFBundleExecutable", info.executable.clone()),
        ("CFBundleIdentifier", info.bundle_id.clone()),
        ("CFBundleInfoDictionaryVersion", "6.0".into()),
        ("CFBundleName", info.display_name.clone()),
        ("CFBundlePackageType", "APPL".into()),
        ("CFBundleShortVersionString", info.version.clone()),
        ("CFBundleVersion", info.build.clone()),
        ("LSApplicationCategoryType", info.category.clone()),
        ("LSMinimumSystemVersion", info.minimum.clone()),
    ];
    if let Some(icon) = &info.icon {
        keys.push(("CFBundleIconFile", icon.clone()));
    }
    keys.sort_by_key(|(key, _)| *key);
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in keys {
        out.push_str(&format!(
            "\t<key>{key}</key>\n\t<string>{}</string>\n",
            escape(&value)
        ));
    }
    // Retina: the window is drawn at the display's own resolution (winit reads the scale).
    out.push_str("\t<key>NSHighResolutionCapable</key>\n\t<true/>\n");
    out.push_str("\t<key>NSSupportsAutomaticGraphicsSwitching</key>\n\t<true/>\n");
    out.push_str("</dict>\n</plist>\n");
    out
}

/// An `.icns` made from the PNG images of a game's `.ico`, one entry for each size macOS has a
/// PNG type for. Written in Rust, so a package made on Windows (100A6) has the same icon.
pub fn icns_from_ico(images: &[IconImage]) -> Result<Vec<u8>, String> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut entries: Vec<([u8; 4], &[u8])> = Vec::new();
    for image in images.iter().filter(|i| i.data.starts_with(PNG)) {
        // An .ico says 0 for 256.
        let size = if image.width == 0 {
            256
        } else {
            u32::from(image.width)
        };
        let kind = match size {
            16 => b"icp4",
            32 => b"icp5",
            64 => b"icp6",
            128 => b"ic07",
            256 => b"ic08",
            _ => continue,
        };
        if entries.iter().all(|(k, _)| k != kind) {
            entries.push((*kind, &image.data));
        }
    }
    if entries.is_empty() {
        return Err(
            "the icon has no PNG image of 16, 32, 64, 128 or 256 pixels for macOS; \
             save the .ico with PNG-compressed images"
                .into(),
        );
    }
    let entries: Vec<([u8; 4], Vec<u8>)> = entries
        .into_iter()
        .map(|(kind, data)| (kind, data.to_vec()))
        .collect();
    crate::app_icons::write_icns(&entries)
}

/// Where each file of a package goes in the bundle: the executable and libraries the player
/// loads from beside itself in `MacOS`, everything else in `Resources`.
fn destination(contents: &Path, name: &std::ffi::OsStr, executable: &std::ffi::OsStr) -> PathBuf {
    let path = Path::new(name);
    if name == executable || path.extension().is_some_and(|e| e == "dylib") {
        contents.join("MacOS").join(name)
    } else {
        contents.join("Resources").join(name)
    }
}

/// Moves a finished package in `package` into `<out>/<display name>.app`, writes its
/// `Info.plist` and icon, and returns the bundle's path.
pub fn wrap(
    project: &ackee_project::Project,
    package: &Path,
    executable: &Path,
    out: &Path,
) -> Result<PathBuf, String> {
    let exe_name = executable
        .file_name()
        .ok_or_else(|| format!("no executable name in {}", executable.display()))?;
    let settings = &project.manifest.package;
    let icon = match (&settings.app_icon, &settings.icon) {
        (Some(png), _) => Some(crate::app_icons::icns(&crate::app_icons::load_source(
            &project.dir.join(png),
        )?)?),
        (None, Some(ico)) => {
            let bytes = std::fs::read(project.dir.join(ico))
                .map_err(|e| format!("cannot read the icon {ico}: {e}"))?;
            let icns = icns_from_ico(&crate::icon::parse_ico(&bytes)?)
                .map_err(|e| format!("{ico}: {e}"))?;
            Some(icns)
        }
        (None, None) => None,
    };
    let icon_name = icon
        .as_ref()
        .map(|_| format!("{}.icns", project.manifest.project.name));
    let info = BundleInfo::of(project, &exe_name.to_string_lossy(), icon_name.clone());
    let app = out.join(format!("{}.app", info.display_name));
    if app.exists() {
        std::fs::remove_dir_all(&app)
            .map_err(|e| format!("cannot replace {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    for dir in ["MacOS", "Resources"] {
        std::fs::create_dir_all(contents.join(dir))
            .map_err(|e| format!("cannot create {}: {e}", contents.join(dir).display()))?;
    }
    let entries = std::fs::read_dir(package)
        .map_err(|e| format!("cannot read {}: {e}", package.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let to = destination(&contents, &entry.file_name(), exe_name);
        std::fs::rename(entry.path(), &to).map_err(|e| {
            format!(
                "cannot move {} into the bundle: {e}",
                entry.path().display()
            )
        })?;
    }
    std::fs::write(contents.join("Info.plist"), info_plist(&info))
        .map_err(|e| format!("cannot write Info.plist: {e}"))?;
    if let (Some(icns), Some(name)) = (icon, icon_name) {
        std::fs::write(contents.join("Resources").join(name), icns)
            .map_err(|e| format!("cannot write the icon: {e}"))?;
    }
    std::fs::write(contents.join("PkgInfo"), b"APPL????")
        .map_err(|e| format!("cannot write PkgInfo: {e}"))?;
    Ok(app)
}

/// How the bundle is signed.
#[derive(Debug, Clone, Default)]
pub struct Signing {
    /// A Developer ID (or Apple Development) identity in the Mac's keychain; ad hoc without.
    pub identity: Option<String>,
    pub entitlements: Option<PathBuf>,
}

/// The `codesign` arguments for one file of the bundle.
pub fn codesign_args(signing: &Signing, path: &Path) -> Vec<String> {
    let mut args = vec!["--force".to_owned(), "--sign".to_owned()];
    match &signing.identity {
        Some(identity) => {
            args.push(identity.clone());
            // The hardened runtime and a secure timestamp: what notarization asks for.
            args.extend(["--options".into(), "runtime".into(), "--timestamp".into()]);
        }
        None => args.push("-".into()),
    }
    if let Some(entitlements) = &signing.entitlements {
        args.push("--entitlements".into());
        args.push(entitlements.display().to_string());
    }
    args.push(path.display().to_string());
    args
}

/// Signs the libraries inside the bundle, then the bundle, as `codesign` wants (inside out).
pub fn sign(app: &Path, signing: &Signing) -> Result<(), String> {
    let macos = app.join("Contents/MacOS");
    let mut libraries: Vec<PathBuf> = std::fs::read_dir(&macos)
        .map_err(|e| format!("cannot read {}: {e}", macos.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "dylib"))
        .collect();
    libraries.sort();
    let library_signing = Signing {
        entitlements: None,
        ..signing.clone()
    };
    for library in &libraries {
        codesign(&codesign_args(&library_signing, library))?;
    }
    codesign(&codesign_args(signing, app))
}

fn codesign(args: &[String]) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/codesign")
        .args(args)
        .output()
        .map_err(|e| format!("could not run codesign: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "codesign failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> BundleInfo {
        BundleInfo {
            executable: "blaster".into(),
            display_name: "Blaster & Co".into(),
            bundle_id: "com.studio.blaster".into(),
            version: "1.2.0".into(),
            build: "42".into(),
            category: "public.app-category.games".into(),
            minimum: "26.0".into(),
            icon: Some("blaster.icns".into()),
        }
    }

    #[test]
    fn the_plist_names_the_game_and_the_oldest_macos() {
        let plist = info_plist(&info());
        for line in [
            "<key>CFBundleExecutable</key>\n\t<string>blaster</string>",
            "<key>CFBundleIdentifier</key>\n\t<string>com.studio.blaster</string>",
            "<key>CFBundleName</key>\n\t<string>Blaster &amp; Co</string>",
            "<key>CFBundleShortVersionString</key>\n\t<string>1.2.0</string>",
            "<key>CFBundleVersion</key>\n\t<string>42</string>",
            "<key>LSMinimumSystemVersion</key>\n\t<string>26.0</string>",
            "<key>CFBundleIconFile</key>\n\t<string>blaster.icns</string>",
            "<key>NSHighResolutionCapable</key>\n\t<true/>",
        ] {
            assert!(plist.contains(line), "missing {line:?} in\n{plist}");
        }
        assert!(plist.starts_with("<?xml"));
        assert!(plist.ends_with("</plist>\n"));
    }

    #[test]
    fn a_bundle_id_is_made_from_the_name_until_one_is_given() {
        assert_eq!(bundle_id_part("my_game 2"), "my-game-2");
        let mut placeholder = info();
        placeholder.bundle_id = format!("com.example.{}", bundle_id_part("blaster"));
        assert!(placeholder.has_placeholder_id());
        assert!(!info().has_placeholder_id());
    }

    #[test]
    fn the_icns_holds_each_png_size_once() {
        let png = |size: u8, tag: u8| IconImage {
            width: size,
            height: size,
            colours: 0,
            planes: 1,
            bit_count: 32,
            data: [b"\x89PNG\r\n\x1a\n".as_slice(), &[tag]].concat(),
        };
        let dib = IconImage {
            data: vec![40, 0, 0, 0],
            ..png(48, 0)
        };
        let icns = icns_from_ico(&[png(16, 1), png(0, 2), png(16, 3), png(48, 4), dib]).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
        // icp4 (16, the first one) then ic08 (256); the 48 has no PNG type and is left out.
        assert_eq!(&icns[8..12], b"icp4");
        assert_eq!(u32::from_be_bytes(icns[12..16].try_into().unwrap()), 8 + 9);
        assert_eq!(icns[16 + 8], 1);
        assert_eq!(&icns[25..29], b"ic08");
        assert_eq!(icns.len(), 8 + 2 * (8 + 9));
        assert!(icns_from_ico(&[png(48, 0)]).is_err());
    }

    #[test]
    fn libraries_go_beside_the_executable_and_the_rest_to_resources() {
        let contents = Path::new("X.app/Contents");
        let exe = std::ffi::OsStr::new("blaster");
        assert_eq!(
            destination(contents, exe, exe),
            contents.join("MacOS/blaster")
        );
        assert_eq!(
            destination(contents, "libsteam_api.dylib".as_ref(), exe),
            contents.join("MacOS/libsteam_api.dylib")
        );
        assert_eq!(
            destination(contents, "game.toml".as_ref(), exe),
            contents.join("Resources/game.toml")
        );
    }

    #[test]
    fn an_identity_signs_for_the_hardened_runtime() {
        let app = Path::new("Blaster.app");
        assert_eq!(
            codesign_args(&Signing::default(), app),
            ["--force", "--sign", "-", "Blaster.app"]
        );
        let signed = Signing {
            identity: Some("Developer ID Application: Studio".into()),
            entitlements: Some("game.entitlements".into()),
        };
        assert_eq!(
            codesign_args(&signed, app),
            [
                "--force",
                "--sign",
                "Developer ID Application: Studio",
                "--options",
                "runtime",
                "--timestamp",
                "--entitlements",
                "game.entitlements",
                "Blaster.app",
            ]
        );
    }
}

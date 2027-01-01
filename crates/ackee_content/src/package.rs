//! Packages: the manifest, writing one, and serving one to the engine.

use std::io;
use std::path::Path;

use ackee_vfs::{Pack, PackWriter, Source};
use serde::{Deserialize, Serialize};

/// The manifest's name in a package.
pub const MANIFEST: &str = "content.ron";
/// The prefab a package is used by, unless its manifest names another.
pub const MAIN: &str = "main.ron";
/// How a package's files name each other.
pub const PACKAGE_PREFIX: &str = "package:";

/// What a package says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    /// The format of the package, 1.
    pub format: u32,
    pub title: String,
    /// What the game calls this sort of content: `track`, `house`.
    pub kind: String,
    /// The content's own version, as its maker counts it.
    pub version: String,
    pub author: String,
    pub description: String,
    /// The prefab it is used by.
    pub main: String,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            format: 1,
            title: String::new(),
            kind: String::new(),
            version: "1.0.0".into(),
            author: String::new(),
            description: String::new(),
            main: MAIN.into(),
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Whether a package may be called `name`: 1 to 64 of `a-z`, `0-9`, `-` and `_`. It is a file's
/// name and a folder's on every platform.
pub fn is_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && (name.bytes()).all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

/// The largest a manifest may be.
const MANIFEST_SIZE: u64 = 64 * 1024;

/// A package's manifest.
pub fn manifest(pack: &Pack) -> io::Result<Manifest> {
    let entry = pack
        .entry(MANIFEST)
        .filter(|entry| !entry.is_removed())
        .ok_or_else(|| invalid(format!("it has no `{MANIFEST}`")))?;
    if entry.size > MANIFEST_SIZE {
        return Err(invalid(format!("its `{MANIFEST}` is over 64 KiB")));
    }
    let bytes = pack.read(MANIFEST)?.unwrap_or_default();
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| invalid(format!("its `{MANIFEST}` is not text")))?;
    ron::from_str(text).map_err(|e| invalid(format!("its `{MANIFEST}` cannot be read: {e}")))
}

/// Names a package's contents: the same files give the same number. Two copies of a package can be
/// told apart by it; it is no proof against someone who sets out to make two alike.
pub fn hash(pack: &Pack) -> u64 {
    let mut all = Vec::new();
    // In name order, which is the pack's own.
    for entry in pack.entries() {
        all.extend((entry.name.len() as u64).to_le_bytes());
        all.extend(entry.name.as_bytes());
        all.extend(entry.hash().to_le_bytes());
    }
    ackee_vfs::content_hash(&all)
}

/// A package's main prefab as the file it is.
pub fn main_file(main: &ackee_scene::format::EntityDesc) -> (String, Vec<u8>) {
    let config = ron::ser::PrettyConfig::new().struct_names(false);
    let text = ron::ser::to_string_pretty(main, config).expect("scene data always serializes");
    (MAIN.to_owned(), text.into_bytes())
}

/// Writes a package to `path`, in place of the one there. The old file stays whole until the new
/// one is.
pub fn write(
    path: &Path,
    manifest: &Manifest,
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> io::Result<()> {
    let config = ron::ser::PrettyConfig::new().struct_names(false);
    let text = ron::ser::to_string_pretty(manifest, config).map_err(|e| invalid(e.to_string()))?;
    let mut writer = PackWriter::new();
    writer.add(MANIFEST, text.into_bytes(), true)?;
    for (name, data) in files {
        if name != MANIFEST {
            writer.add(&name, data, true)?;
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("ackpak.tmp");
    writer.write(&temp)?;
    std::fs::rename(&temp, path)
}

/// Packs a folder with a `content.ron` in it. Packages, and files and folders whose names start
/// with a dot, are left out.
pub fn pack_folder(folder: &Path, out: &Path) -> io::Result<Manifest> {
    let text = std::fs::read_to_string(folder.join(MANIFEST)).map_err(|e| {
        let at = folder.join(MANIFEST);
        io::Error::new(e.kind(), format!("cannot read `{}`: {e}", at.display()))
    })?;
    let manifest: Manifest =
        ron::from_str(&text).map_err(|e| invalid(format!("`{MANIFEST}`: {e}")))?;
    let mut files = Vec::new();
    let mut folders = vec![(folder.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                return Err(invalid(format!(
                    "`{}` has a name that is not text",
                    entry.path().display()
                )));
            };
            // Packages too: this one, when it is written into the folder it is made from.
            if name.starts_with('.') || name.ends_with(".ackpak") {
                continue;
            }
            let name = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push((entry.path(), format!("{name}/")));
            } else if kind.is_file() {
                files.push((name, std::fs::read(entry.path())?));
            }
        }
    }
    files.sort();
    write(out, &manifest, files)?;
    Ok(manifest)
}

/// A package as the engine reads it under `folder`: `package:` in its text files becomes that
/// folder, so what they name is found.
#[derive(Debug)]
pub struct Installed {
    pack: Pack,
    folder: String,
}

impl Installed {
    /// `folder` is relative to the assets and ends in no slash.
    pub fn new(pack: Pack, folder: &str) -> Self {
        Self {
            pack,
            folder: format!("{folder}/"),
        }
    }
}

impl Source for Installed {
    fn contains(&self, name: &str) -> bool {
        self.pack.contains(name)
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let bytes =
            (self.pack.read(name)?).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if !name.ends_with(".ron") {
            return Ok(bytes);
        }
        let text = String::from_utf8(bytes).map_err(|_| invalid("it is not text"))?;
        Ok(text
            .replace(
                &format!("\"{PACKAGE_PREFIX}"),
                &format!("\"{}", self.folder),
            )
            .into_bytes())
    }
}

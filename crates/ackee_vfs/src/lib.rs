//! Virtual file system: game files come from mounted `.ackpak` packs, or from the disk.
//!
//! A packaged game mounts its pack at a directory (usually one that doesn't exist on disk,
//! like `<game>/content`). Every engine load (scenes, prefabs, input maps, textures, models,
//! sounds) goes through [`read`], so paths under that directory resolve inside the pack and
//! everything else, such as save files, still comes from the disk.

pub mod pack;

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

pub use pack::{Pack, PackEntry, PackWriter};

struct Mount {
    root: PathBuf,
    pack: Arc<Pack>,
}

static MOUNTS: RwLock<Vec<Mount>> = RwLock::new(Vec::new());

/// Mounts `pack` at `root`. Later mounts take priority over earlier ones.
pub fn mount(root: impl AsRef<Path>, pack: Pack) {
    let root = lexical_normalize(root.as_ref());
    MOUNTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Mount {
            root,
            pack: Arc::new(pack),
        });
}

/// Removes every pack mounted at `root`.
pub fn unmount(root: impl AsRef<Path>) {
    let root = lexical_normalize(root.as_ref());
    MOUNTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|mount| mount.root != root);
}

/// Whether any pack is mounted.
pub fn has_mounts() -> bool {
    !MOUNTS.read().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// The pack and entry name for `path`, if a mounted pack contains it.
fn find(path: &Path) -> Option<(Arc<Pack>, String)> {
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    if mounts.is_empty() {
        return None;
    }
    let path = lexical_normalize(path);
    mounts.iter().rev().find_map(|mount| {
        let relative = path.strip_prefix(&mount.root).ok()?;
        let name = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        mount
            .pack
            .contains(&name)
            .then(|| (Arc::clone(&mount.pack), name))
    })
}

/// Reads a file from the mounted packs, `None` when no pack has it.
pub fn read_packed(path: impl AsRef<Path>) -> Option<io::Result<Vec<u8>>> {
    let (pack, name) = find(path.as_ref())?;
    Some(
        pack.read(&name)
            .and_then(|data| data.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, name))),
    )
}

/// Reads a file from the mounted packs, falling back to the disk.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    match read_packed(path) {
        Some(result) => result,
        None => std::fs::read(path),
    }
}

/// [`read`] as UTF-8 text.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// Whether [`read`] would find a file.
pub fn is_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    find(path).is_some() || path.is_file()
}

/// Whether the file comes from a pack (packed files never change, so they aren't watched).
pub fn is_packed(path: impl AsRef<Path>) -> bool {
    find(path.as_ref()).is_some()
}

/// Resolves `.` and `..` without touching the disk, so paths into packs need not exist.
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_shadow_the_disk_under_their_root() {
        let dir = std::env::temp_dir().join(format!("ackee_vfs_mount_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.txt"), "from disk").unwrap();

        let root = dir.join("content");
        let mut writer = PackWriter::new();
        writer
            .add("levels/one.ron", b"packed level".to_vec(), true)
            .unwrap();
        mount(&root, Pack::from_bytes(writer.to_bytes()).unwrap());

        assert!(has_mounts());
        let level = root.join("levels").join("one.ron");
        assert_eq!(read_to_string(&level).unwrap(), "packed level");
        assert_eq!(
            read_to_string(root.join("levels/../levels/./one.ron")).unwrap(),
            "packed level"
        );
        assert!(is_file(&level) && is_packed(&level));
        assert!(!is_file(root.join("levels/two.ron")));
        assert_eq!(
            read(root.join("missing.ron")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(read_to_string(dir.join("disk.txt")).unwrap(), "from disk");
        assert!(!is_packed(dir.join("disk.txt")));

        unmount(&root);
        assert!(read(&level).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn normalizes_lexically() {
        assert_eq!(
            lexical_normalize(Path::new("a/./b/../c")),
            PathBuf::from("a").join("c")
        );
        assert_eq!(lexical_normalize(Path::new("../x")), PathBuf::from("../x"));
    }
}

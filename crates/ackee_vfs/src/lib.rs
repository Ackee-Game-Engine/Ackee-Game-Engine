//! Virtual file system: game files come from mounted sources (`.ackpak` packs, directories,
//! later HTTP), or from the disk.
//!
//! A packaged game mounts its pack at a directory (usually one that doesn't exist on disk,
//! like `<game>/content`). Every engine load (scenes, prefabs, input maps, textures, models,
//! sounds) goes through [`read`] or [`read_async`], so paths under that directory resolve in
//! the pack and everything else, such as save files, still comes from the disk.
//!
//! The disk fallback is the `disk` feature (on by default). Builds without it, such as the
//! web player, only see mounted sources.

pub mod pack;
pub mod reader;
pub mod task;

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub use pack::{Pack, PackEntry, PackFile, PackFileWriter, PackSink, PackWriter, content_hash};
pub use reader::{ReadSeek, Reader};

pub mod layers;
pub use task::{Pending, set_worker_delay, spawn_blocking};

/// Where mounted files come from. Names are relative, with `/` separators.
pub trait Source: Send + Sync + std::fmt::Debug {
    fn contains(&self, name: &str) -> bool;

    /// Whether the source says the file is gone, hiding it in the sources mounted before it
    /// (a patch pack's removal, Phase 44a). None by default.
    fn removes(&self, _name: &str) -> bool {
        false
    }

    /// Reads a file, blocking.
    fn read(&self, name: &str) -> io::Result<Vec<u8>>;

    /// Opens a file to be read a piece at a time (Phase 39b: a sound that streams). The
    /// default reads it whole and hands it over from memory; sources that can do better
    /// override it.
    fn open(&self, name: &str) -> io::Result<Reader> {
        self.read(name).map(Reader::from_bytes)
    }

    /// A file's length in bytes. The default reads it; sources that know override it.
    fn size(&self, name: &str) -> io::Result<u64> {
        self.read(name).map(|bytes| bytes.len() as u64)
    }

    /// When a file was last written, for a source whose files change while it is mounted (a
    /// directory). `None` by default: a pack's never do.
    fn modified(&self, _name: &str) -> Option<std::time::SystemTime> {
        None
    }

    /// Reads a file without blocking the caller. The default runs [`Source::read`] on the I/O
    /// workers; sources that are asynchronous by nature override it.
    fn read_async(self: Arc<Self>, name: &str) -> Pending<io::Result<Vec<u8>>>
    where
        Self: 'static,
    {
        let name = name.to_owned();
        spawn_blocking(move || self.read(&name))
    }
}

impl Source for Pack {
    fn contains(&self, name: &str) -> bool {
        Pack::contains(self, name)
    }

    fn removes(&self, name: &str) -> bool {
        Pack::removes(self, name)
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        Pack::read(self, name)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, name))
    }

    fn open(&self, name: &str) -> io::Result<Reader> {
        self.open_entry(name)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, name))
    }

    fn size(&self, name: &str) -> io::Result<u64> {
        self.entry(name)
            .filter(|entry| !entry.is_removed())
            .map(|entry| entry.size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, name))
    }
}

/// The files under a directory, as a mountable source (a development build mounting loose
/// assets where a pack would go, say).
#[derive(Debug, Clone)]
pub struct DirectorySource {
    root: PathBuf,
}

impl DirectorySource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The disk path for `name`, refusing names that leave the directory.
    fn path(&self, name: &str) -> Option<PathBuf> {
        let name = pack::normalize_name(name)?;
        Some(self.root.join(name))
    }
}

impl Source for DirectorySource {
    fn contains(&self, name: &str) -> bool {
        self.path(name).is_some_and(|p| p.is_file())
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.checked(name)?)
    }

    fn open(&self, name: &str) -> io::Result<Reader> {
        Reader::from_file(std::fs::File::open(self.checked(name)?)?)
    }

    fn size(&self, name: &str) -> io::Result<u64> {
        Ok(std::fs::metadata(self.checked(name)?)?.len())
    }

    fn modified(&self, name: &str) -> Option<std::time::SystemTime> {
        std::fs::metadata(self.path(name)?).ok()?.modified().ok()
    }
}

impl DirectorySource {
    fn checked(&self, name: &str) -> io::Result<PathBuf> {
        self.path(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, name))
    }
}

struct Mount {
    root: PathBuf,
    source: Arc<dyn SourceObject>,
}

/// [`Source`] with `read_async` callable through `Arc<dyn _>`.
trait SourceObject: Source {
    fn read_async_shared(self: Arc<Self>, name: &str) -> Pending<io::Result<Vec<u8>>>;
}

impl<S: Source + 'static> SourceObject for S {
    fn read_async_shared(self: Arc<Self>, name: &str) -> Pending<io::Result<Vec<u8>>> {
        Source::read_async(self, name)
    }
}

static MOUNTS: RwLock<Vec<Mount>> = RwLock::new(Vec::new());
/// Counts the changes to [`MOUNTS`], so a [`Stamp`] of a mounted file goes stale when a mount
/// is added or taken away (a DLC's pack, say) and what the path finds may have changed.
static MOUNTS_CHANGED: AtomicU64 = AtomicU64::new(0);

/// Mounts `pack` at `root`. Later mounts take priority over earlier ones.
pub fn mount(root: impl AsRef<Path>, pack: Pack) {
    mount_source(root, pack);
}

/// Mounts any source at `root`. Later mounts take priority over earlier ones.
pub fn mount_source(root: impl AsRef<Path>, source: impl Source + 'static) {
    let root = lexical_normalize(root.as_ref());
    MOUNTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Mount {
            root,
            source: Arc::new(source),
        });
    MOUNTS_CHANGED.fetch_add(1, Ordering::Relaxed);
}

/// Removes every source mounted at `root`.
pub fn unmount(root: impl AsRef<Path>) {
    let root = lexical_normalize(root.as_ref());
    MOUNTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|mount| mount.root != root);
    MOUNTS_CHANGED.fetch_add(1, Ordering::Relaxed);
}

/// Says a mounted source's files have changed (the live link put one in a mounted directory),
/// so every [`Stamp`] of a mounted file goes stale.
pub fn mounted_files_changed() {
    MOUNTS_CHANGED.fetch_add(1, Ordering::Relaxed);
}

/// When the file [`read`] would find was last written: a watcher's question. `None` for a file
/// in a pack, which is never written, and where there is no such file.
pub fn modified(path: impl AsRef<Path>) -> Option<std::time::SystemTime> {
    let path = path.as_ref();
    match find(path) {
        Some((source, name)) => source.modified(&name),
        None if removed(path) => None,
        None => std::fs::metadata(path).ok()?.modified().ok(),
    }
}

/// Whether anything is mounted.
pub fn has_mounts() -> bool {
    !MOUNTS.read().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// The source and file name for `path`, if a mounted source contains it.
fn find(path: &Path) -> Option<(Arc<dyn SourceObject>, String)> {
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    if mounts.is_empty() {
        return None;
    }
    let path = lexical_normalize(path);
    // The most recent mount that has the file or says it is gone decides.
    for mount in mounts.iter().rev() {
        let Ok(relative) = path.strip_prefix(&mount.root) else {
            continue;
        };
        let name = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if mount.source.contains(&name) {
            return Some((Arc::clone(&mount.source), name));
        }
        if mount.source.removes(&name) {
            return None;
        }
    }
    None
}

/// Whether a mounted source says `path` is gone (Phase 44a): not in the mounts, and not to be
/// looked for on the disk beneath them either.
fn removed(path: &Path) -> bool {
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    let path = lexical_normalize(path);
    for mount in mounts.iter().rev() {
        let Ok(relative) = path.strip_prefix(&mount.root) else {
            continue;
        };
        let name = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if mount.source.contains(&name) {
            return false;
        }
        if mount.source.removes(&name) {
            return true;
        }
    }
    false
}

/// Reads a file from the mounted sources, `None` when no source has it.
pub fn read_packed(path: impl AsRef<Path>) -> Option<io::Result<Vec<u8>>> {
    let (source, name) = find(path.as_ref())?;
    Some(source.read(&name))
}

/// Reads a file from the mounted sources, falling back to the disk. Recorded in a trace
/// while one records (Phase 85a).
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    let start = ackee_core::trace::is_recording().then(ackee_core::trace::now);
    let result = match read_packed(path) {
        Some(result) => result,
        None if removed(path) => Err(gone(path)),
        None => read_disk(path),
    };
    if let Some(start) = start {
        traced(path, start, &result);
    }
    result
}

/// Files a read in the trace.
fn traced(path: &Path, start: std::time::Duration, result: &io::Result<Vec<u8>>) {
    let bytes = result.as_ref().map_or(0, |data| data.len() as u64);
    ackee_core::trace::asset_load(path, start, bytes, result.is_ok());
}

/// Opens a file from the mounted sources or the disk to be read a piece at a time (Phase 39b):
/// a file on the disk or stored as it is in a pack is never in memory whole.
pub fn open(path: impl AsRef<Path>) -> io::Result<Reader> {
    let path = path.as_ref();
    match find(path) {
        Some((source, name)) => source.open(&name),
        None if removed(path) => Err(gone(path)),
        None => open_disk(path),
    }
}

/// A file's length in bytes, from the mounted sources or the disk, without reading it.
pub fn size(path: impl AsRef<Path>) -> io::Result<u64> {
    let path = path.as_ref();
    match find(path) {
        Some((source, name)) => source.size(&name),
        None if removed(path) => Err(gone(path)),
        None => size_disk(path),
    }
}

fn gone(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("`{}` is removed by a mounted patch", path.display()),
    )
}

/// Reads a file from the mounted sources or the disk without blocking the caller.
pub fn read_async(path: impl AsRef<Path>) -> Pending<io::Result<Vec<u8>>> {
    let path = path.as_ref();
    match find(path) {
        Some((source, name)) => source.read_async_shared(&name),
        None if removed(path) => Pending::ready(Err(gone(path))),
        None if cfg!(feature = "disk") => {
            let path = path.to_owned();
            spawn_blocking(move || {
                let start = ackee_core::trace::is_recording().then(ackee_core::trace::now);
                let result = read_disk(&path);
                if let Some(start) = start {
                    traced(&path, start, &result);
                }
                result
            })
        }
        None => Pending::ready(read_disk(path)),
    }
}

#[cfg(feature = "disk")]
fn read_disk(path: &Path) -> io::Result<Vec<u8>> {
    std::fs::read(path)
}

#[cfg(not(feature = "disk"))]
fn read_disk(path: &Path) -> io::Result<Vec<u8>> {
    Err(not_mounted(path))
}

#[cfg(feature = "disk")]
fn open_disk(path: &Path) -> io::Result<Reader> {
    Reader::from_file(std::fs::File::open(path)?)
}

#[cfg(not(feature = "disk"))]
fn open_disk(path: &Path) -> io::Result<Reader> {
    Err(not_mounted(path))
}

#[cfg(feature = "disk")]
fn size_disk(path: &Path) -> io::Result<u64> {
    Ok(std::fs::metadata(path)?.len())
}

#[cfg(not(feature = "disk"))]
fn size_disk(path: &Path) -> io::Result<u64> {
    Err(not_mounted(path))
}

#[cfg(not(feature = "disk"))]
fn not_mounted(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("`{}` isn't in a mounted source", path.display()),
    )
}

/// [`read`] as UTF-8 text.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// Whether [`read`] would find a file.
pub fn is_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    find(path).is_some() || (cfg!(feature = "disk") && !removed(path) && path.is_file())
}

/// Whether the file comes from a mounted source (those aren't watched for changes).
pub fn is_packed(path: impl AsRef<Path>) -> bool {
    find(path.as_ref()).is_some()
}

/// What a file is now, cheaply, so something parsed from it can be kept and used again for as
/// long as the stamp stays the same: a file read on every spawn (a prefab, a model's settings)
/// need not be read and parsed on every spawn.
///
/// A mounted file is stamped with the mounts as they stand (mounted sources aren't watched
/// for changes, see [`is_packed`]; a mount added or taken away changes the stamp). A file on
/// the disk is stamped with its modification time and length. `None` where there is no telling
/// (no such file), which is never to be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stamp {
    Mounted(u64),
    #[cfg(feature = "disk")]
    Disk(std::time::SystemTime, u64),
}

/// The [`Stamp`] of `path` as it is now.
pub fn stamp(path: impl AsRef<Path>) -> Option<Stamp> {
    let path = path.as_ref();
    // Read before the lookup: a mount changing in between leaves the stamp already stale.
    let generation = MOUNTS_CHANGED.load(Ordering::Relaxed);
    if find(path).is_some() {
        return Some(Stamp::Mounted(generation));
    }
    #[cfg(feature = "disk")]
    if !removed(path) {
        let meta = std::fs::metadata(path).ok()?;
        return Some(Stamp::Disk(meta.modified().ok()?, meta.len()));
    }
    None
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
    fn a_later_pack_overrides_and_removes_what_an_earlier_one_has() {
        let dir = std::env::temp_dir().join(format!("ackee_vfs_layers_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("content")).unwrap();
        // A file on the disk under the root: a removal hides it too.
        std::fs::write(dir.join("content/loose.ron"), "loose").unwrap();
        let root = dir.join("content");
        let mut base = PackWriter::new();
        base.add("a.ron", b"base a".to_vec(), false).unwrap();
        base.add("b.ron", b"base b".to_vec(), false).unwrap();
        base.add("c.ron", b"base c".to_vec(), false).unwrap();
        let mut patch = PackWriter::new();
        patch.add("b.ron", b"patched b".to_vec(), false).unwrap();
        patch.remove("c.ron").unwrap();
        patch.remove("loose.ron").unwrap();
        mount(&root, Pack::from_bytes(base.to_bytes()).unwrap());
        mount(&root, Pack::from_bytes(patch.to_bytes()).unwrap());
        assert_eq!(read_to_string(root.join("a.ron")).unwrap(), "base a");
        assert_eq!(read_to_string(root.join("b.ron")).unwrap(), "patched b");
        assert!(read(root.join("c.ron")).is_err() && !is_file(root.join("c.ron")));
        assert!(read(root.join("loose.ron")).is_err() && !is_file(root.join("loose.ron")));
        assert!(read_async(root.join("c.ron")).wait().is_err());
        // A pack mounted after the patch that has the file again brings it back.
        let mut again = PackWriter::new();
        again.add("c.ron", b"mod c".to_vec(), false).unwrap();
        mount(&root, Pack::from_bytes(again.to_bytes()).unwrap());
        assert_eq!(read_to_string(root.join("c.ron")).unwrap(), "mod c");
        unmount(&root);
        let _ = std::fs::remove_dir_all(&dir);
    }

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

        // The same files without blocking.
        assert_eq!(read_async(&level).wait().unwrap(), b"packed level");
        assert_eq!(
            read_async(dir.join("disk.txt")).wait().unwrap(),
            b"from disk"
        );
        assert_eq!(
            read_async(root.join("missing.ron"))
                .wait()
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        unmount(&root);
        assert!(read(&level).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn directories_mount_like_packs_and_later_mounts_win() {
        let dir = std::env::temp_dir().join(format!("ackee_vfs_dir_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("loose/textures")).unwrap();
        std::fs::write(dir.join("loose/textures/a.png"), "loose a").unwrap();
        std::fs::write(dir.join("loose/b.txt"), "loose b").unwrap();

        let root = dir.join("mounted");
        let mut writer = PackWriter::new();
        writer.add("b.txt", b"packed b".to_vec(), false).unwrap();
        writer.add("c.txt", b"packed c".to_vec(), false).unwrap();
        mount(&root, Pack::from_bytes(writer.to_bytes()).unwrap());
        mount_source(&root, DirectorySource::new(dir.join("loose")));

        assert_eq!(read(root.join("textures/a.png")).unwrap(), b"loose a");
        assert_eq!(
            read(root.join("b.txt")).unwrap(),
            b"loose b",
            "the later mount wins"
        );
        assert_eq!(
            read(root.join("c.txt")).unwrap(),
            b"packed c",
            "earlier mounts fill gaps"
        );
        assert_eq!(
            read_async(root.join("textures/a.png")).wait().unwrap(),
            b"loose a"
        );
        // Names can't climb out of a mounted directory.
        assert!(!DirectorySource::new(dir.join("loose")).contains("../loose/b.txt"));

        unmount(&root);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Phase 39b: a file opens to be read in pieces from a pack, a mounted directory or the
    /// disk, and its size is known without reading it.
    #[test]
    fn files_open_from_every_source_and_know_their_size() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("ackee_vfs_open_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("loose")).unwrap();
        std::fs::write(dir.join("disk.ogg"), vec![5u8; 3000]).unwrap();
        std::fs::write(dir.join("loose/dir.ogg"), vec![6u8; 2000]).unwrap();
        let root = dir.join("content");
        let mut writer = PackWriter::new();
        writer.add("packed.ogg", vec![7u8; 1000], false).unwrap();
        mount(&root, Pack::from_bytes(writer.to_bytes()).unwrap());
        mount_source(&root, DirectorySource::new(dir.join("loose")));
        for (path, byte, len) in [
            (dir.join("disk.ogg"), 5u8, 3000u64),
            (root.join("dir.ogg"), 6, 2000),
            (root.join("packed.ogg"), 7, 1000),
        ] {
            assert_eq!(size(&path).unwrap(), len, "{}", path.display());
            let mut reader = open(&path).unwrap();
            assert_eq!(reader.len(), len);
            assert!(!reader.is_in_memory(), "{}", path.display());
            let mut all = Vec::new();
            reader.read_to_end(&mut all).unwrap();
            assert_eq!(all, vec![byte; len as usize]);
        }
        assert!(open(root.join("missing.ogg")).is_err());
        assert!(size(root.join("missing.ogg")).is_err());
        unmount(&root);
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

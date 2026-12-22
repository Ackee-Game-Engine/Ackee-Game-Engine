//! The `.ackpak` content pack: one file holding a game's cooked assets.
//!
//! ```text
//! header   magic "ACKPAK\r\n", u32 version, u32 entry count, u64 index size
//! index    per entry: u32 name length, name (UTF-8, `/`-separated, relative),
//!          u64 data offset, u64 stored size, u64 size, u32 flags, u64 FNV-1a hash of the data
//! data     entry bytes, LZ4-compressed when the flags say so
//! ```
//!
//! All integers are little-endian. Offsets count from the start of the file.
//!
//! **Version 2** (Phase 44a) adds one flag: a *removed* entry, which stores nothing and says the
//! file is gone. A patch pack mounted over the pack it patches uses it for a file the new
//! version no longer has, so that the base's copy is hidden. A writer with no removed entries
//! still writes version 1, byte for byte as before; readers take both.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::reader::{Backing, Range, Reader};

pub const MAGIC: &[u8; 8] = b"ACKPAK\r\n";
pub const VERSION: u32 = 2;
/// The version a pack without removed entries is written as.
const VERSION_WITHOUT_REMOVALS: u32 = 1;
const HEADER_SIZE: u64 = 8 + 4 + 4 + 8;
const FLAG_LZ4: u32 = 1;
const FLAG_REMOVED: u32 = 2;

/// Entries smaller than this are stored uncompressed.
const MIN_COMPRESS_SIZE: usize = 64;

/// One file in a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackEntry {
    pub name: String,
    offset: u64,
    stored_size: u64,
    pub size: u64,
    flags: u32,
    hash: u64,
}

impl PackEntry {
    pub fn is_compressed(&self) -> bool {
        self.flags & FLAG_LZ4 != 0
    }

    /// Whether the entry says the file is gone (a patch's removal) rather than holding it.
    pub fn is_removed(&self) -> bool {
        self.flags & FLAG_REMOVED != 0
    }

    pub fn stored_size(&self) -> u64 {
        self.stored_size
    }

    /// The [`content_hash`] of the entry's uncompressed data.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// Where the entry's stored bytes start in the pack. Two entries with the same contents
    /// share one copy ([`PackWriter::to_bytes`]), and so an offset.
    pub fn offset(&self) -> u64 {
        self.offset
    }
}

/// Builds a pack in memory.
#[derive(Debug, Default)]
pub struct PackWriter {
    files: BTreeMap<String, (Vec<u8>, bool)>,
    /// Files the pack says are gone (Phase 44a).
    removed: std::collections::BTreeSet<String>,
}

impl PackWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds (or replaces) a file. `compress` lets the writer LZ4-compress it when that saves space.
    pub fn add(&mut self, name: &str, data: Vec<u8>, compress: bool) -> io::Result<()> {
        let name = normalize_name(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{name}` is not a relative pack path"),
            )
        })?;
        self.removed.remove(&name);
        self.files.insert(name, (data, compress));
        Ok(())
    }

    /// Records that a file is gone: mounted over a pack that has it, this pack hides it.
    pub fn remove(&mut self, name: &str) -> io::Result<()> {
        let name = normalize_name(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{name}` is not a relative pack path"),
            )
        })?;
        self.files.remove(&name);
        self.removed.insert(name);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.files.len() + self.removed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.removed.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        normalize_name(name).is_some_and(|name| self.files.contains_key(&name))
    }

    /// Serializes the pack. Entries are sorted by name, so equal inputs give identical bytes.
    ///
    /// Two entries with the same contents and the same compression are stored once, both
    /// index entries pointing at the one copy (Phase 28i): a streamed texture's levels are side
    /// entries of their own, and a kit's shared atlas cooked into every model that carries it,
    /// or a level of detail beside its model, would otherwise store the same megabytes again
    /// under each name. Readers see no difference: an entry is an offset and a size, and two
    /// of them may name the same bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        /// Where a stored copy is: offset, stored size, flags, and the data it holds.
        type Copy<'a> = (u64, u64, u32, &'a [u8]);
        let mut blobs = Vec::with_capacity(self.files.len());
        let mut entries = Vec::with_capacity(self.files.len());
        let mut offset = 0u64;
        // Stored copies by (hash, size, compression).
        let mut copies: HashMap<(u64, u64, bool), Vec<Copy<'_>>> = HashMap::new();
        for (name, (data, compress)) in &self.files {
            let hash = content_hash(data);
            let key = (hash, data.len() as u64, *compress);
            if let Some(&(at, stored_size, flags, _)) = copies
                .get(&key)
                .and_then(|found| found.iter().find(|copy| copy.3 == data.as_slice()))
            {
                entries.push(PackEntry {
                    name: name.clone(),
                    offset: at,
                    stored_size,
                    size: data.len() as u64,
                    flags,
                    hash,
                });
                continue;
            }
            let packed = (*compress && data.len() >= MIN_COMPRESS_SIZE)
                .then(|| lz4_flex::compress(data))
                .filter(|packed| packed.len() < data.len());
            let (stored, flags) = match packed {
                Some(packed) => (packed, FLAG_LZ4),
                None => (data.clone(), 0),
            };
            entries.push(PackEntry {
                name: name.clone(),
                offset,
                stored_size: stored.len() as u64,
                size: data.len() as u64,
                flags,
                hash,
            });
            copies.entry(key).or_default().push((
                offset,
                stored.len() as u64,
                flags,
                data.as_slice(),
            ));
            offset += stored.len() as u64;
            blobs.push(stored);
        }

        let head = header_and_index(entries, &self.removed, None);
        let mut bytes = Vec::with_capacity(head.len() + offset as usize);
        bytes.extend_from_slice(&head);
        for blob in blobs {
            bytes.extend_from_slice(&blob);
        }
        bytes
    }

    pub fn write(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(path)?;
        file.write_all(&self.to_bytes())?;
        file.sync_all()
    }
}

/// The header and index of a pack whose stored data follows them, for `entries` (offsets from
/// the start of the data) and the `removed` names. The data starts at `data_at`, or right behind
/// the index without one. Sorted by name, so equal inputs give identical bytes.
fn header_and_index(
    mut entries: Vec<PackEntry>,
    removed: &std::collections::BTreeSet<String>,
    data_at: Option<u64>,
) -> Vec<u8> {
    for name in removed {
        entries.push(PackEntry {
            name: name.clone(),
            offset: 0,
            stored_size: 0,
            size: 0,
            flags: FLAG_REMOVED,
            hash: content_hash(&[]),
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));

    let mut index = Vec::new();
    for entry in &entries {
        index.extend_from_slice(&(entry.name.len() as u32).to_le_bytes());
        index.extend_from_slice(entry.name.as_bytes());
        index.extend_from_slice(&[0; 8]); // offset, patched below
        index.extend_from_slice(&entry.stored_size.to_le_bytes());
        index.extend_from_slice(&entry.size.to_le_bytes());
        index.extend_from_slice(&entry.flags.to_le_bytes());
        index.extend_from_slice(&entry.hash.to_le_bytes());
    }
    let data_start = data_at.unwrap_or(HEADER_SIZE + index.len() as u64);
    let mut cursor = 0;
    for entry in &entries {
        cursor += 4 + entry.name.len();
        index[cursor..cursor + 8].copy_from_slice(&(data_start + entry.offset).to_le_bytes());
        cursor += 8 + 8 + 8 + 4 + 8;
    }

    let mut bytes = Vec::with_capacity(HEADER_SIZE as usize + index.len());
    bytes.extend_from_slice(MAGIC);
    let version = match removed.is_empty() {
        true => VERSION_WITHOUT_REMOVALS,
        false => VERSION,
    };
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(index.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&index);
    bytes
}

/// Something a cook adds files to: a pack built in memory ([`PackWriter`]) or one written to
/// its file as it goes ([`PackFileWriter`]).
pub trait PackSink {
    /// Adds (or replaces) a file; `compress` lets the writer LZ4-compress it when that saves
    /// space.
    fn add(&mut self, name: &str, data: Vec<u8>, compress: bool) -> io::Result<()>;

    /// Says, before anything is added, that the names and sizes of the files to come will take
    /// about `bytes`: room a sink that writes as it goes can leave for them. Only a hint.
    fn expect_index(&mut self, _bytes: u64) {}

    /// Adds files in order, exactly as [`Self::add`] would one by one; a sink that can work on
    /// several at once does.
    fn add_all(&mut self, files: Vec<PackFile>) -> io::Result<()> {
        files
            .into_iter()
            .try_for_each(|file| self.add(&file.name, file.data, file.compress))
    }
}

/// A file on its way into a pack ([`PackSink::add_all`]).
#[derive(Debug, Clone)]
pub struct PackFile {
    pub name: String,
    pub data: Vec<u8>,
    /// Whether the writer may LZ4-compress it when that saves space.
    pub compress: bool,
}

impl PackSink for PackWriter {
    fn add(&mut self, name: &str, data: Vec<u8>, compress: bool) -> io::Result<()> {
        PackWriter::add(self, name, data, compress)
    }
}

/// Writes a pack to its file as its files are added, keeping only the index in memory: what a
/// cook of a game whose cooked assets are many gigabytes writes through, where [`PackWriter`]
/// would hold all of them, and its pack twice more as it serialized it (ADR 0161).
///
/// The stored data goes to `<pack>.part` beside the pack as it comes; [`Self::finish`] writes
/// the header and index and moves the data in behind them. With [`Self::leave_room`] the data
/// goes in behind room left for both, and the part file becomes the pack as it is, rather than
/// being written a second time. Two files with the same contents and
/// compression are stored once, as [`PackWriter::to_bytes`] stores them, told apart by SHA-256. Files added in name order make exactly [`PackWriter::to_bytes`]'s bytes; in
/// another order, the same index over the data in the order it came. A file added twice keeps
/// the second, and the first's bytes stay in the pack unnamed.
pub struct PackFileWriter {
    path: std::path::PathBuf,
    part_path: std::path::PathBuf,
    part: io::BufWriter<File>,
    /// Bytes left at the start of the part file for the header and index.
    room: u64,
    offset: u64,
    entries: BTreeMap<String, PackEntry>,
    removed: std::collections::BTreeSet<String>,
    /// Stored copies by (SHA-256, compression): their offsets, stored sizes and flags.
    copies: HashMap<([u8; 32], bool), StoredCopy>,
}

/// Where a stored copy is: its offset in the data, its stored size and its flags.
type StoredCopy = (u64, u64, u32);

impl std::fmt::Debug for PackFileWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackFileWriter")
            .field("path", &self.path)
            .field("entries", &self.entries.len())
            .field("bytes", &self.offset)
            .finish_non_exhaustive()
    }
}

impl PackFileWriter {
    /// Starts a pack at `path`, making its folder if it has none. Nothing is at `path` until
    /// [`Self::finish`].
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_owned();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut part_path = path.clone().into_os_string();
        part_path.push(".part");
        let part_path = std::path::PathBuf::from(part_path);
        let part = io::BufWriter::with_capacity(1 << 20, File::create(&part_path)?);
        Ok(Self {
            path,
            part_path,
            part,
            room: 0,
            offset: 0,
            entries: BTreeMap::new(),
            removed: std::collections::BTreeSet::new(),
            copies: HashMap::new(),
        })
    }

    /// Leaves `bytes` at the start of the pack for its header and index. More than they turn
    /// out to need stays as zeros between them and the data, which no reader looks at; with less,
    /// [`Self::finish`] copies the data as it does without. Only before the first file.
    pub fn leave_room(&mut self, bytes: u64) -> io::Result<()> {
        if self.offset == 0 {
            self.part.seek(SeekFrom::Start(bytes))?;
            self.room = bytes;
        }
        Ok(())
    }

    /// Adds (or replaces) a file, as [`PackWriter::add`]; its bytes go to disk now.
    pub fn add(&mut self, name: &str, data: Vec<u8>, compress: bool) -> io::Result<()> {
        self.add_all(vec![PackFile {
            name: name.to_owned(),
            data,
            compress,
        }])
    }

    /// [`Self::add`] for several files, in order: hashed and compressed on the workers, written
    /// here. The pack is the one adding them one by one makes.
    pub fn add_all(&mut self, files: Vec<PackFile>) -> io::Result<()> {
        use ackee_core::tasks::par_map;
        use sha2::{Digest, Sha256};

        struct Hashed {
            name: String,
            data: Vec<u8>,
            compress: bool,
            hash: u64,
            sha: [u8; 32],
        }
        let mut hashed = Vec::with_capacity(files.len());
        for file in par_map(files, |file| {
            let name = normalize_name(&file.name).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("`{}` is not a relative pack path", file.name),
                )
            })?;
            Ok::<_, io::Error>(Hashed {
                name,
                hash: content_hash(&file.data),
                sha: Sha256::digest(&file.data).into(),
                data: file.data,
                compress: file.compress,
            })
        }) {
            hashed.push(file?);
        }
        // Each content the pack does not have yet, once: only those are compressed.
        let mut coming = std::collections::HashSet::new();
        let fresh: Vec<bool> = hashed
            .iter()
            .map(|file| {
                let key = (file.sha, file.compress);
                !self.copies.contains_key(&key) && coming.insert(key)
            })
            .collect();
        let packed = par_map(hashed.iter().zip(&fresh).collect(), |(file, fresh)| {
            (*fresh && file.compress && file.data.len() >= MIN_COMPRESS_SIZE)
                .then(|| lz4_flex::compress(&file.data))
                .filter(|packed| packed.len() < file.data.len())
        });
        for (file, packed) in hashed.into_iter().zip(packed) {
            self.removed.remove(&file.name);
            let key = (file.sha, file.compress);
            let (offset, stored_size, flags) = match self.copies.get(&key) {
                Some(copy) => *copy,
                None => {
                    let (stored, flags) = match &packed {
                        Some(packed) => (packed.as_slice(), FLAG_LZ4),
                        None => (file.data.as_slice(), 0),
                    };
                    self.part.write_all(stored)?;
                    let copy = (self.offset, stored.len() as u64, flags);
                    self.offset += stored.len() as u64;
                    self.copies.insert(key, copy);
                    copy
                }
            };
            self.entries.insert(
                file.name.clone(),
                PackEntry {
                    name: file.name,
                    offset,
                    stored_size,
                    size: file.data.len() as u64,
                    flags,
                    hash: file.hash,
                },
            );
        }
        Ok(())
    }

    /// Records that a file is gone, as [`PackWriter::remove`].
    pub fn remove(&mut self, name: &str) -> io::Result<()> {
        let name = normalize_name(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{name}` is not a relative pack path"),
            )
        })?;
        self.entries.remove(&name);
        self.removed.insert(name);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len() + self.removed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.removed.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        normalize_name(name).is_some_and(|name| self.entries.contains_key(&name))
    }

    /// The bytes of stored data written so far.
    pub fn data_bytes(&self) -> u64 {
        self.offset
    }

    /// Gives up the pack: nothing is written at its path and the part file is removed.
    pub fn abandon(self) {
        let Self {
            part, part_path, ..
        } = self;
        drop(part);
        let _ = std::fs::remove_file(part_path);
    }

    /// Writes the pack: its header and index, then the data, which is copied out of the part
    /// file and the part file removed.
    pub fn finish(mut self) -> io::Result<()> {
        self.part.flush()?;
        let mut part = self
            .part
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        let entries: Vec<PackEntry> = self.entries.into_values().collect();
        if self.room > 0 {
            let head = header_and_index(entries.clone(), &self.removed, Some(self.room));
            if head.len() as u64 <= self.room {
                // A pack of empty files has no data to have made the file this long.
                part.set_len(self.room + self.offset)?;
                part.seek(SeekFrom::Start(0))?;
                part.write_all(&head)?;
                part.sync_all()?;
                drop(part);
                return std::fs::rename(&self.part_path, &self.path);
            }
        }
        drop(part);
        let head = header_and_index(entries, &self.removed, None);
        let mut out = io::BufWriter::with_capacity(1 << 20, File::create(&self.path)?);
        out.write_all(&head)?;
        let mut data = File::open(&self.part_path)?;
        data.seek(SeekFrom::Start(self.room))?;
        let mut data = io::BufReader::with_capacity(1 << 20, data);
        io::copy(&mut data, &mut out)?;
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(data);
        std::fs::remove_file(&self.part_path)
    }
}

impl PackSink for PackFileWriter {
    fn add(&mut self, name: &str, data: Vec<u8>, compress: bool) -> io::Result<()> {
        PackFileWriter::add(self, name, data, compress)
    }

    fn add_all(&mut self, files: Vec<PackFile>) -> io::Result<()> {
        PackFileWriter::add_all(self, files)
    }

    fn expect_index(&mut self, bytes: u64) {
        // Without the room the pack is written the longer way.
        let _ = self.leave_room(bytes);
    }
}

/// A pack opened for reading. Entry data is read on demand.
pub struct Pack {
    entries: BTreeMap<String, PackEntry>,
    source: Backing,
}

impl std::fmt::Debug for Pack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pack")
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl Pack {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut header = [0u8; HEADER_SIZE as usize];
        file.read_exact(&mut header)
            .map_err(|_| invalid("truncated pack header"))?;
        let (count, index_size) = parse_header(&header)?;
        let file_size = file.metadata()?.len();
        if HEADER_SIZE + index_size > file_size {
            return Err(invalid("pack index runs past the end of the file"));
        }
        let mut index = vec![0u8; index_size as usize];
        file.read_exact(&mut index)?;
        let entries = parse_index(&index, count, file_size)?;
        Ok(Self {
            entries,
            source: Backing::File(Arc::new(Mutex::new(file))),
        })
    }

    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        let header = bytes
            .get(..HEADER_SIZE as usize)
            .ok_or_else(|| invalid("truncated pack header"))?;
        let (count, index_size) = parse_header(header)?;
        let index = usize::try_from(HEADER_SIZE + index_size)
            .ok()
            .and_then(|end| bytes.get(HEADER_SIZE as usize..end))
            .ok_or_else(|| invalid("pack index runs past the end of the data"))?;
        let entries = parse_index(index, count, bytes.len() as u64)?;
        Ok(Self {
            entries,
            source: Backing::Memory(Arc::new(bytes)),
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = &PackEntry> {
        self.entries.values()
    }

    pub fn entry(&self, name: &str) -> Option<&PackEntry> {
        self.entries.get(&normalize_name(name)?)
    }

    /// Whether the pack holds the file (a removed entry does not hold it).
    pub fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some_and(|entry| !entry.is_removed())
    }

    /// Whether the pack says the file is gone.
    pub fn removes(&self, name: &str) -> bool {
        self.entry(name).is_some_and(PackEntry::is_removed)
    }

    /// Reads and verifies a file; `Ok(None)` when the pack has no such file.
    pub fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(entry) = self.entry(name).filter(|entry| !entry.is_removed()) else {
            return Ok(None);
        };
        let stored = match &self.source {
            Backing::File(file) => {
                let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
                file.seek(SeekFrom::Start(entry.offset))?;
                let mut stored = vec![0u8; entry.stored_size as usize];
                file.read_exact(&mut stored)?;
                stored
            }
            Backing::Memory(bytes) => {
                let start = entry.offset as usize;
                bytes[start..start + entry.stored_size as usize].to_vec()
            }
        };
        let data = if entry.is_compressed() {
            lz4_flex::decompress(&stored, entry.size as usize)
                .map_err(|e| invalid(format!("`{}`: {e}", entry.name)))?
        } else {
            stored
        };
        if data.len() as u64 != entry.size || content_hash(&data) != entry.hash {
            return Err(invalid(format!("`{}` is corrupt", entry.name)));
        }
        Ok(Some(data))
    }

    /// Opens a file to be read a piece at a time (Phase 39b); `Ok(None)` when the pack has no
    /// such file.
    ///
    /// An entry stored as it is reads straight from the pack, never more than a buffer's worth
    /// at a time: its hash is checked as it opens by reading it through in chunks, so a
    /// corrupt file is refused as [`Pack::read`] refuses it. A compressed entry can only be
    /// decompressed whole, so it is read whole and handed over from memory.
    pub fn open_entry(&self, name: &str) -> io::Result<Option<Reader>> {
        let Some(entry) = self.entry(name).filter(|entry| !entry.is_removed()) else {
            return Ok(None);
        };
        if entry.is_compressed() {
            return Ok(self.read(name)?.map(Reader::from_bytes));
        }
        let mut range = Range::new(self.source.clone(), entry.offset, entry.size);
        let mut hash = HASH_START;
        range.hash(|chunk| hash = hash_more(hash, chunk))?;
        if hash != entry.hash {
            return Err(invalid(format!("`{}` is corrupt", entry.name)));
        }
        Ok(Some(Reader::new(range, entry.size)))
    }
}

fn parse_header(header: &[u8]) -> io::Result<(u32, u64)> {
    if &header[..8] != MAGIC {
        return Err(invalid("not an Ackee pack (bad magic)"));
    }
    let version = u32::from_le_bytes(header[8..12].try_into().expect("4 bytes"));
    if !(VERSION_WITHOUT_REMOVALS..=VERSION).contains(&version) {
        return Err(invalid(format!(
            "pack version {version} is not supported (expected {VERSION}); cook the assets again"
        )));
    }
    let count = u32::from_le_bytes(header[12..16].try_into().expect("4 bytes"));
    let index_size = u64::from_le_bytes(header[16..24].try_into().expect("8 bytes"));
    Ok((count, index_size))
}

fn parse_index(
    mut index: &[u8],
    count: u32,
    file_size: u64,
) -> io::Result<BTreeMap<String, PackEntry>> {
    fn take<'a>(index: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
        if index.len() < n {
            return Err(invalid("truncated pack index"));
        }
        let (head, tail) = index.split_at(n);
        *index = tail;
        Ok(head)
    }
    fn u32_at(index: &mut &[u8]) -> io::Result<u32> {
        Ok(u32::from_le_bytes(take(index, 4)?.try_into().expect("4")))
    }
    fn u64_at(index: &mut &[u8]) -> io::Result<u64> {
        Ok(u64::from_le_bytes(take(index, 8)?.try_into().expect("8")))
    }

    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let name_len = u32_at(&mut index)? as usize;
        let name = std::str::from_utf8(take(&mut index, name_len)?)
            .map_err(|_| invalid("pack entry name is not UTF-8"))?
            .to_owned();
        let entry = PackEntry {
            offset: u64_at(&mut index)?,
            stored_size: u64_at(&mut index)?,
            size: u64_at(&mut index)?,
            flags: u32_at(&mut index)?,
            hash: u64_at(&mut index)?,
            name: normalize_name(&name)
                .ok_or_else(|| invalid(format!("bad pack entry name `{name}`")))?,
        };
        if entry
            .offset
            .checked_add(entry.stored_size)
            .is_none_or(|end| end > file_size)
        {
            return Err(invalid(format!("`{name}` runs past the end of the pack")));
        }
        entries.insert(entry.name.clone(), entry);
    }
    Ok(entries)
}

/// `a/./b\c` -> `a/b/c`; `None` for absolute paths or paths leaving the root.
pub fn normalize_name(name: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if name.starts_with(['/', '\\']) || name.contains(':') {
        return None;
    }
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The 64-bit FNV-1a hash packs store for every entry. Formats that record the hashes of the
/// files they refer to (terrain manifests name their tiles' hashes) use it too, so the
/// recorded hash equals the pack entry's.
pub fn content_hash(data: &[u8]) -> u64 {
    hash_more(HASH_START, data)
}

/// [`content_hash`]'s starting value.
const HASH_START: u64 = 0xcbf2_9ce4_8422_2325;

/// [`content_hash`] carried on over more bytes: hashing a file in pieces gives what hashing it
/// whole does.
fn hash_more(hash: u64, data: &[u8]) -> u64 {
    data.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_entry_stores_nothing_and_says_the_file_is_gone() {
        let plain = sample().to_bytes();
        assert_eq!(
            &plain[8..12],
            &1u32.to_le_bytes(),
            "no removals: version 1, as before"
        );
        let mut writer = sample();
        writer.remove("level.ron").unwrap();
        writer.remove("old/gone.ron").unwrap();
        let bytes = writer.to_bytes();
        assert_eq!(&bytes[8..12], &2u32.to_le_bytes());
        let pack = Pack::from_bytes(bytes).unwrap();
        assert!(!pack.contains("level.ron") && pack.removes("level.ron"));
        assert!(pack.removes("old/gone.ron") && pack.read("old/gone.ron").unwrap().is_none());
        assert!(pack.contains("textures/grid.png") && !pack.removes("textures/grid.png"));
        // Adding a removed file again takes the removal back.
        writer.add("level.ron", b"back".to_vec(), false).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes()).unwrap();
        assert_eq!(pack.read("level.ron").unwrap().unwrap(), b"back");
    }

    fn sample() -> PackWriter {
        let mut writer = PackWriter::new();
        writer
            .add("textures/grid.png", vec![7; 1000], true)
            .unwrap();
        writer
            .add("level.ron", b"(entities: [])".to_vec(), true)
            .unwrap();
        writer
            .add("sounds\\raw.wav", (0..=255).collect(), false)
            .unwrap();
        writer
    }

    /// Files with repeats among them (compressed and not), and one added twice.
    fn files() -> Vec<(&'static str, Vec<u8>, bool)> {
        vec![
            ("a/level.ron", b"(entities: [])".to_vec(), true),
            ("a/tex.m0", vec![7; 5000], true),
            ("b/tex.m0", vec![7; 5000], true),
            ("b/raw.wav", (0..=255).collect(), false),
            ("c/raw.wav", (0..=255).collect(), false),
            ("c/same.wav", (0..=255).collect(), true),
            ("d/twice.txt", b"first".to_vec(), false),
            ("d/twice.txt", b"second".to_vec(), false),
        ]
    }

    /// The streaming writer makes the in-memory writer's bytes from files added in name order,
    /// and a pack that reads the same from them in any order; it leaves no part file behind.
    #[test]
    fn a_pack_written_as_it_goes_is_the_pack_built_in_memory() {
        let dir = std::env::temp_dir().join(format!("ackee_vfs_streamed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut memory = PackWriter::new();
        let mut streamed = PackFileWriter::create(dir.join("sorted.ackpak")).unwrap();
        // Each name once: a name added twice keeps its first bytes in the file, unnamed.
        let mut sorted = files();
        sorted.sort_by_key(|(name, ..)| *name);
        sorted.dedup_by_key(|(name, ..)| *name);
        for (name, data, compress) in &sorted {
            memory.add(name, data.clone(), *compress).unwrap();
            streamed.add(name, data.clone(), *compress).unwrap();
        }
        memory.remove("gone.txt").unwrap();
        streamed.remove("gone.txt").unwrap();
        assert_eq!(streamed.len(), memory.len());
        streamed.finish().unwrap();
        let bytes = std::fs::read(dir.join("sorted.ackpak")).unwrap();
        assert_eq!(bytes, memory.to_bytes());
        assert!(!dir.join("sorted.ackpak.part").exists());

        let mut shuffled = PackFileWriter::create(dir.join("shuffled.ackpak")).unwrap();
        for (name, data, compress) in files().into_iter().rev() {
            shuffled.add(name, data, compress).unwrap();
        }
        // Each content once: the 5000 sevens (compressed), the 256 bytes stored plain and
        // compressed (which does not shrink them, so plain again), the scene, and both texts.
        let stored = 256 + 256 + 14 + 5 + 6;
        assert!(
            shuffled.data_bytes() < stored + 100,
            "{}",
            shuffled.data_bytes()
        );
        shuffled.finish().unwrap();
        let pack = Pack::open(dir.join("shuffled.ackpak")).unwrap();
        for (name, data, _) in files().into_iter().filter(|(n, ..)| *n != "d/twice.txt") {
            assert_eq!(pack.read(name).unwrap().unwrap(), data, "{name}");
        }
        assert_eq!(
            pack.read("d/twice.txt").unwrap().unwrap(),
            b"first",
            "added last"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files added together make the pack that adding them one by one makes, repeats within the
    /// batch and of earlier ones included.
    #[test]
    fn files_added_together_make_the_same_pack() {
        let dir = std::env::temp_dir().join(format!("ackee_vfs_batches_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut one_by_one = PackFileWriter::create(dir.join("one.ackpak")).unwrap();
        for (name, data, compress) in files() {
            one_by_one.add(name, data, compress).unwrap();
        }
        one_by_one.finish().unwrap();
        let one_by_one = std::fs::read(dir.join("one.ackpak")).unwrap();
        for batch in [2, 3, files().len()] {
            let mut together = PackFileWriter::create(dir.join("batch.ackpak")).unwrap();
            for files in files().chunks(batch) {
                let files = files.iter().map(|(name, data, compress)| PackFile {
                    name: (*name).to_owned(),
                    data: data.clone(),
                    compress: *compress,
                });
                together.add_all(files.collect()).unwrap();
            }
            together.finish().unwrap();
            assert!(
                std::fs::read(dir.join("batch.ackpak")).unwrap() == one_by_one,
                "by {batch}"
            );
        }
        // With room left for the index, and with too little of it, over a pack already there.
        for room in [4096, 40] {
            let mut roomy = PackFileWriter::create(dir.join("batch.ackpak")).unwrap();
            roomy.leave_room(room).unwrap();
            for (name, data, compress) in files() {
                roomy.add(name, data, compress).unwrap();
            }
            roomy.finish().unwrap();
            assert!(!dir.join("batch.ackpak.part").exists());
            let bytes = std::fs::read(dir.join("batch.ackpak")).unwrap();
            assert_eq!(
                bytes == one_by_one,
                room == 40,
                "copied when it does not fit"
            );
            let pack = Pack::open(dir.join("batch.ackpak")).unwrap();
            let expected = Pack::open(dir.join("one.ackpak")).unwrap();
            assert_eq!(pack.entries().count(), expected.entries().count());
            for entry in expected.entries() {
                assert_eq!(
                    pack.read(&entry.name).unwrap(),
                    expected.read(&entry.name).unwrap(),
                    "{}",
                    entry.name
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_in_memory_and_on_disk() {
        let bytes = sample().to_bytes();
        assert_eq!(bytes, sample().to_bytes(), "packs are deterministic");
        let pack = Pack::from_bytes(bytes.clone()).unwrap();
        let names: Vec<_> = pack.entries().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["level.ron", "sounds/raw.wav", "textures/grid.png"]);
        assert_eq!(
            pack.read("textures/grid.png").unwrap().unwrap(),
            vec![7; 1000]
        );
        assert!(pack.entry("textures/grid.png").unwrap().is_compressed());
        assert!(
            !pack.entry("level.ron").unwrap().is_compressed(),
            "too small"
        );
        assert!(!pack.entry("sounds/raw.wav").unwrap().is_compressed());
        assert_eq!(
            pack.read("./sounds/../sounds/raw.wav").unwrap().unwrap(),
            (0..=255).collect::<Vec<u8>>()
        );
        assert_eq!(pack.read("missing.ron").unwrap(), None);

        let path =
            std::env::temp_dir().join(format!("ackee_vfs_pack_{}.ackpak", std::process::id()));
        sample().write(&path).unwrap();
        let pack = Pack::open(&path).unwrap();
        assert_eq!(pack.read("level.ron").unwrap().unwrap(), b"(entities: [])");
        assert_eq!(pack.read("textures/grid.png").unwrap().unwrap().len(), 1000);
        drop(pack);
        let _ = std::fs::remove_file(path);
    }

    /// Identical contents are stored once; every name still reads them, and different
    /// contents, or the same contents stored differently, are never merged.
    #[test]
    fn identical_entries_share_one_copy() {
        let level: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut once = PackWriter::new();
        once.add("a.png.m0", level.clone(), true).unwrap();
        let mut twice = PackWriter::new();
        twice.add("a.png.m0", level.clone(), true).unwrap();
        twice.add("b.png.m0", level.clone(), true).unwrap();
        let mut other = level.clone();
        other[100] ^= 1;
        twice.add("c.png.m0", other.clone(), true).unwrap();
        twice.add("d.raw", level.clone(), false).unwrap();
        let bytes = twice.to_bytes();
        let pack = Pack::from_bytes(bytes.clone()).unwrap();
        for name in ["a.png.m0", "b.png.m0", "d.raw"] {
            assert_eq!(pack.read(name).unwrap().unwrap(), level, "{name}");
        }
        assert_eq!(pack.read("c.png.m0").unwrap().unwrap(), other);
        let (a, b) = (
            pack.entry("a.png.m0").unwrap(),
            pack.entry("b.png.m0").unwrap(),
        );
        assert_eq!(a.offset, b.offset, "one copy");
        assert_ne!(a.offset, pack.entry("c.png.m0").unwrap().offset);
        assert_ne!(a.offset, pack.entry("d.raw").unwrap().offset);
        // The data region is exactly the three distinct copies: the second name costs its
        // index entry and nothing more.
        let copies: BTreeMap<u64, u64> = pack
            .entries()
            .map(|entry| (entry.offset, entry.stored_size))
            .collect();
        assert_eq!(copies.len(), 3);
        let start = *copies.keys().next().unwrap();
        assert_eq!(start + copies.values().sum::<u64>(), bytes.len() as u64);
        assert_eq!(bytes, twice.to_bytes(), "still deterministic");
        // A pack with nothing to share is the bytes it always was: one entry, one copy.
        let single = Pack::from_bytes(once.to_bytes()).unwrap();
        assert_eq!(single.entries().count(), 1);
    }

    /// Phase 39b: an entry stored as it is opens as a reader over its range of the pack, on
    /// the disk or in memory, and reads, seeks and checks its hash a chunk at a time; a
    /// compressed one is handed over whole.
    #[test]
    fn entries_open_to_be_read_in_pieces() {
        use std::io::{Read, Seek, SeekFrom};
        let raw: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 253) as u8).collect();
        let mut writer = sample();
        writer.add("music/long.ogg", raw.clone(), false).unwrap();
        let path =
            std::env::temp_dir().join(format!("ackee_vfs_ranges_{}.ackpak", std::process::id()));
        writer.write(&path).unwrap();
        for pack in [
            Pack::open(&path).unwrap(),
            Pack::from_bytes(writer.to_bytes()).unwrap(),
        ] {
            let mut reader = pack.open_entry("music/long.ogg").unwrap().unwrap();
            assert_eq!(reader.len(), raw.len() as u64);
            assert!(!reader.is_in_memory(), "read where it is");
            let mut all = Vec::new();
            reader.read_to_end(&mut all).unwrap();
            assert_eq!(all, raw);
            reader.seek(SeekFrom::Start(150_000)).unwrap();
            let mut four = [0u8; 4];
            reader.read_exact(&mut four).unwrap();
            assert_eq!(four, raw[150_000..150_004]);
            assert_eq!(
                reader.seek(SeekFrom::End(-1)).unwrap(),
                raw.len() as u64 - 1
            );
            assert_eq!(
                reader.seek(SeekFrom::Current(-9)).unwrap(),
                raw.len() as u64 - 10
            );
            assert!(reader.seek(SeekFrom::Current(-1_000_000)).is_err());
            // Two readers on one pack do not move each other.
            let mut a = pack.open_entry("music/long.ogg").unwrap().unwrap();
            let mut b = pack.open_entry("sounds/raw.wav").unwrap().unwrap();
            let (mut x, mut y) = ([0u8; 3], [0u8; 3]);
            a.read_exact(&mut x).unwrap();
            b.read_exact(&mut y).unwrap();
            a.read_exact(&mut x).unwrap();
            assert_eq!((x, y), ([raw[3], raw[4], raw[5]], [0, 1, 2]));
            // Compressed entries can only be decompressed whole.
            let packed = pack.open_entry("textures/grid.png").unwrap().unwrap();
            assert!(packed.is_in_memory());
            assert!(pack.open_entry("missing.ogg").unwrap().is_none());
        }
        // A corrupt byte is caught as the entry opens.
        let mut bytes = writer.to_bytes();
        let at = Pack::from_bytes(bytes.clone())
            .unwrap()
            .entry("music/long.ogg")
            .unwrap()
            .offset as usize
            + 99_000;
        bytes[at] ^= 1;
        let error = Pack::from_bytes(bytes)
            .unwrap()
            .open_entry("music/long.ogg")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_bad_packs() {
        assert!(Pack::from_bytes(b"not a pack at all, really".to_vec()).is_err());
        let mut bytes = sample().to_bytes();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        let pack = Pack::from_bytes(bytes).unwrap();
        let error = pack.read("textures/grid.png").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        let bytes = sample().to_bytes();
        assert!(Pack::from_bytes(bytes[..bytes.len() - 10].to_vec()).is_err());
        let mut future = sample().to_bytes();
        future[8] = 99;
        assert!(Pack::from_bytes(future).is_err());
    }

    #[test]
    fn names_stay_inside_the_pack() {
        assert_eq!(normalize_name("a/./b\\c").as_deref(), Some("a/b/c"));
        assert_eq!(normalize_name("a/../b").as_deref(), Some("b"));
        assert_eq!(normalize_name("../escape"), None);
        assert_eq!(normalize_name("/abs"), None);
        assert_eq!(normalize_name("C:/abs"), None);
        assert_eq!(normalize_name(""), None);
        assert!(PackWriter::new().add("../x", Vec::new(), false).is_err());
    }
}

//! The derived-data cache: what a cook step produced, stored under a key made of everything
//! the step read, in a local directory and optionally a shared one (a network drive).
//!
//! An entry is a file named by its key, with a header that says what it is and a hash of its
//! payload, so a half-written or damaged entry -- an interrupted cook, a flaky share -- reads
//! as a miss rather than as wrong bytes. Entries are written to a temporary name and renamed
//! into place, so two cooks writing the same key at once leave one whole entry.

use std::path::{Path, PathBuf};

use crate::id::hex;

/// What every entry starts with.
const MAGIC: &[u8; 8] = b"ACKDDC1\0";

/// A cache key: SHA-256 over what went into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CacheKey(pub [u8; 32]);

impl CacheKey {
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }
}

/// Builds a [`CacheKey`] from parts. Each part is written with its length, so `("ab", "c")`
/// and `("a", "bc")` are different keys.
pub struct KeyBuilder(hmac_sha256::Hash);

impl std::fmt::Debug for KeyBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyBuilder")
    }
}

impl Default for KeyBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyBuilder {
    pub fn new() -> Self {
        Self(hmac_sha256::Hash::new())
    }

    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        self.bytes(text.as_bytes())
    }

    pub fn number(&mut self, number: u64) -> &mut Self {
        self.bytes(&number.to_le_bytes())
    }

    pub fn flag(&mut self, flag: bool) -> &mut Self {
        self.number(u64::from(flag))
    }

    pub fn finish(self) -> CacheKey {
        CacheKey(self.0.finalize())
    }
}

/// How the cache did over a cook.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheCounts {
    pub hits: usize,
    /// Hits that came from the shared directory (counted in `hits` too).
    pub shared_hits: usize,
    pub misses: usize,
}

/// The cache: a local directory, and a shared one read when the local one misses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedDataCache {
    pub local: PathBuf,
    pub shared: Option<PathBuf>,
}

impl DerivedDataCache {
    pub fn new(local: PathBuf, shared: Option<PathBuf>) -> Self {
        Self { local, shared }
    }

    fn file(dir: &Path, key: &CacheKey) -> PathBuf {
        let name = key.to_hex();
        dir.join(&name[..2]).join(format!("{name}.ddc"))
    }

    /// The entry for `key`: the local one, else the shared one (copied into the local
    /// directory). The bool says whether it came from the shared directory.
    pub fn get(&self, key: &CacheKey) -> Option<(Vec<u8>, bool)> {
        if let Some(payload) = read_entry(&Self::file(&self.local, key)) {
            return Some((payload, false));
        }
        let shared = self.shared.as_deref()?;
        let payload = read_entry(&Self::file(shared, key))?;
        let _ = write_entry(&Self::file(&self.local, key), &payload);
        Some((payload, true))
    }

    /// Whether the local directory has an entry for `key`, without reading it.
    pub fn contains(&self, key: &CacheKey) -> bool {
        Self::file(&self.local, key).is_file()
    }

    /// Stores an entry locally and in the shared directory. A write that fails (a full disk, a
    /// share that went away) is not the cook's failure: the cook has its result already.
    pub fn put(&self, key: &CacheKey, payload: &[u8]) {
        let _ = write_entry(&Self::file(&self.local, key), payload);
        if let Some(shared) = &self.shared {
            let file = Self::file(shared, key);
            if !file.is_file() {
                let _ = write_entry(&file, payload);
            }
        }
    }
}

fn read_entry(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 40 || &bytes[..8] != MAGIC {
        return None;
    }
    let payload = &bytes[40..];
    (hmac_sha256::Hash::hash(payload)[..] == bytes[8..40]).then(|| payload.to_vec())
}

fn write_entry(path: &Path, payload: &[u8]) -> Result<(), String> {
    let mut bytes = Vec::with_capacity(payload.len() + 40);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&hmac_sha256::Hash::hash(payload));
    bytes.extend_from_slice(payload);
    crate::registry::write_atomically(path, &bytes)
}

/// A little writer and reader for payloads: lengths as `u64` little-endian.
#[derive(Debug, Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn number(&mut self, number: u64) {
        self.0.extend_from_slice(&number.to_le_bytes());
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
    }

    pub fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }
}

/// Reads what a [`Writer`] wrote; `None` on anything short or malformed.
#[derive(Debug)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn number(&mut self) -> Option<u64> {
        let (head, rest) = self.0.split_at_checked(8)?;
        self.0 = rest;
        Some(u64::from_le_bytes(head.try_into().ok()?))
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = usize::try_from(self.number()?).ok()?;
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    pub fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ackee-assetdb-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn keys_separate_their_parts() {
        let mut a = KeyBuilder::new();
        a.text("ab").text("c");
        let mut b = KeyBuilder::new();
        b.text("a").text("bc");
        assert_ne!(a.finish(), b.finish());
    }

    #[test]
    fn a_shared_directory_answers_a_local_miss_and_damage_is_a_miss() {
        let dir = scratch("ddc");
        let one = DerivedDataCache::new(dir.join("one"), Some(dir.join("shared")));
        let two = DerivedDataCache::new(dir.join("two"), Some(dir.join("shared")));
        let mut key = KeyBuilder::new();
        key.text("texture");
        let key = key.finish();
        assert_eq!(one.get(&key), None);
        one.put(&key, b"cooked bytes");
        assert_eq!(one.get(&key), Some((b"cooked bytes".to_vec(), false)));
        // A second machine misses locally and hits the share, then has it locally.
        assert_eq!(two.get(&key), Some((b"cooked bytes".to_vec(), true)));
        assert_eq!(two.get(&key), Some((b"cooked bytes".to_vec(), false)));
        // A damaged entry is a miss.
        let file = DerivedDataCache::file(&dir.join("one"), &key);
        let mut bytes = std::fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&file, bytes).unwrap();
        let alone = DerivedDataCache::new(dir.join("one"), None);
        assert_eq!(alone.get(&key), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn payloads_read_back() {
        let mut writer = Writer::default();
        writer.text("a.png");
        writer.number(7);
        writer.bytes(&[1, 2, 3]);
        let mut reader = Reader(&writer.0);
        assert_eq!(reader.text(), Some("a.png"));
        assert_eq!(reader.number(), Some(7));
        assert_eq!(reader.bytes(), Some(&[1u8, 2, 3][..]));
        assert!(reader.is_empty());
        assert_eq!(reader.number(), None);
    }
}

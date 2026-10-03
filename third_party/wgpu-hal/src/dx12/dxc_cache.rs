//! Ackee: engine change (no wgpu release has it). See third_party/PATCHES.md.
//!
//! A cache of DXC's output across runs. wgpu compiles every pipeline's HLSL with DXC each time
//! a process starts, which is most of D3D12's cold start; this keeps the DXIL DXC produced on
//! disk and hands it back on the next run when nothing that could change it has changed.
//!
//! An entry is keyed by the SHA-256 (computed with Windows' BCrypt) of:
//!
//! - a format tag, which a change to this file's layout or key bumps;
//! - DXC's identity: its version, its commit, the validator's version, and the size and
//!   modification time of `dxcompiler.dll` and the `dxil.dll` beside it, so a DXC swapped for
//!   another build of the same version misses;
//! - every argument the compile is given, in order (entry point, target profile, flags);
//! - the HLSL itself.
//!
//! Entries are files `<dir>/v1/<hh>/<hash>.dxil`, where `<hh>` is the hash's first byte in hex.
//! Each starts with a header -- a magic number, the key, the payload's own SHA-256 and its
//! length -- that is checked before the DXIL is used, so a truncated, corrupted or misplaced
//! file is rejected (and compiled and written again) rather than handed to the driver. Files
//! are written to a temporary name and renamed into place, so a reader never sees half of one.
//! Compile errors are never cached, and neither is FXC's output.
//!
//! The directory is chosen with [`set_dxc_cache_directory`] before the instance is created
//! (the compiler is set up with the instance); without one nothing is cached.

use alloc::{string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

/// The layout of an entry and of its key. Bumped whenever either changes.
const FORMAT_TAG: &[u8] = b"ackee wgpu-hal dxc cache v1";
/// The subdirectory entries of this format live in.
const FORMAT_DIR: &str = "v1";
/// The first bytes of every entry.
const MAGIC: [u8; 8] = *b"AKDXIL01";
/// The header: the magic, the key, the payload's SHA-256 and its length.
const HEADER_LEN: usize = 8 + 32 + 32 + 8;

static DIRECTORY: Mutex<Option<PathBuf>> = Mutex::new(None);
static IDENTITY_SALT: Mutex<Option<String>> = Mutex::new(None);

/// Where D3D12 instances created from now on keep DXC's output across runs; `None` (the
/// default) caches nothing. Entries go under `<directory>/v1`.
///
/// The directory is read when an instance sets up its shader compiler, so it applies to
/// instances created after the call.
pub fn set_dxc_cache_directory(directory: Option<PathBuf>) {
    *DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()) = directory;
}

/// The directory [`set_dxc_cache_directory`] chose.
pub fn dxc_cache_directory() -> Option<PathBuf> {
    DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Mixes `salt` into the DXC identity of instances created from now on, as a different DXC
/// would change it. For tests of the cache's keying.
#[doc(hidden)]
pub fn set_dxc_cache_identity_salt(salt: Option<String>) {
    *IDENTITY_SALT.lock().unwrap_or_else(|e| e.into_inner()) = salt;
}

/// What a D3D12 instance's DXC cache has done since the instance was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DxcCacheStats {
    /// Compiles answered from the cache.
    pub hits: u64,
    /// Compiles the cache had no entry for (DXC ran).
    pub misses: u64,
    /// Entries found but refused (a bad header, key, length or checksum); DXC ran instead.
    pub rejected: u64,
    /// Entries DXC produced that could not be written.
    pub write_failures: u64,
}

/// What a DXC build is, as far as its output can depend on it.
#[derive(Debug, Default)]
pub(super) struct DxcIdentity {
    pub description: String,
}

impl DxcIdentity {
    /// The identity of the DXC loaded from `dxc_path` (or found by the DLL search under that
    /// name), with `version` and `commit` from the compiler and `validator` from DXC's
    /// validator.
    pub(super) fn dynamic(
        dxc_path: &Path,
        version: (u32, u32),
        commit: Option<(u32, String)>,
        validator: Option<(u32, u32)>,
    ) -> Self {
        use core::fmt::Write as _;
        let mut description = String::new();
        let _ = write!(description, "dynamic dxc {}.{}", version.0, version.1);
        match commit {
            Some((count, hash)) => {
                let _ = write!(description, "; commit {count} {hash}");
            }
            None => description.push_str("; no commit info"),
        }
        match validator {
            Some((major, minor)) => {
                let _ = write!(description, "; validator {major}.{minor}");
            }
            None => description.push_str("; no validator version"),
        }
        let compiler = loaded_path(dxc_path);
        let _ = write!(description, "; dxcompiler {}", file_stamp(&compiler));
        let dxil = compiler.with_file_name("dxil.dll");
        let _ = write!(description, "; dxil {}", file_stamp(&dxil));
        Self { description }
    }

    /// The identity of a statically linked DXC.
    #[cfg_attr(not(static_dxc), allow(unused))]
    pub(super) fn static_dxc() -> Self {
        Self {
            description: alloc::format!(
                "static dxc (wgpu-hal {}, mach-dxcompiler-rs)",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }
}

/// The file actually loaded for `path`: itself when it names a file, otherwise the module the
/// DLL search found under its file name.
fn loaded_path(path: &Path) -> PathBuf {
    if path.is_file() {
        return path.to_path_buf();
    }
    use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("dxcompiler.dll"));
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string; the handle is only read for its path.
    let Ok(module) = (unsafe { GetModuleHandleW(windows::core::PCWSTR(wide.as_ptr())) }) else {
        return path.to_path_buf();
    };
    let mut buffer = alloc::vec![0u16; 32768];
    // SAFETY: the buffer is writable for its whole length.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    if length == 0 || length >= buffer.len() {
        return path.to_path_buf();
    }
    use std::os::windows::ffi::OsStringExt as _;
    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]))
}

/// A file's size and modification time, or why there are none.
fn file_stamp(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            alloc::format!("{} bytes, modified {modified}", metadata.len())
        }
        Err(_) => String::from("absent"),
    }
}

/// SHA-256 of `bytes`, from Windows' CNG.
fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    // SAFETY: the pseudo-handle needs no opening; input and output are valid slices.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut out) };
    status.is_ok().then_some(out)
}

fn hex(bytes: &[u8]) -> String {
    use core::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Appends `bytes` with its length in front, so no two sequences of fields hash alike.
fn push_field(key: &mut Vec<u8>, bytes: &[u8]) {
    key.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    key.extend_from_slice(bytes);
}

/// An instance's cache: where its entries are, what its DXC is, and what it has done.
#[derive(Debug)]
pub(super) struct DxcCache {
    /// `<directory>/v1`.
    dir: PathBuf,
    /// The identity, as it goes into every key.
    identity: Vec<u8>,
    hits: AtomicU64,
    misses: AtomicU64,
    rejected: AtomicU64,
    write_failures: AtomicU64,
}

/// A key: the SHA-256 of what a compile depends on.
#[derive(Clone, Copy, Debug)]
pub(super) struct DxcCacheKey([u8; 32]);

impl DxcCache {
    /// The cache for an instance compiling with `identity`'s DXC, or `None` when no directory
    /// is set.
    pub(super) fn new(identity: DxcIdentity) -> Option<Self> {
        let directory = dxc_cache_directory()?;
        let mut description = identity.description;
        if let Some(salt) = IDENTITY_SALT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            description.push_str("; salt ");
            description.push_str(salt);
        }
        log::debug!(
            "DXC cache in {} for {description}",
            directory.display()
        );
        Some(Self {
            dir: directory.join(FORMAT_DIR),
            identity: description.into_bytes(),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            write_failures: AtomicU64::new(0),
        })
    }

    pub(super) fn stats(&self) -> DxcCacheStats {
        DxcCacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            write_failures: self.write_failures.load(Ordering::Relaxed),
        }
    }

    /// The key for compiling `source` with `arguments`.
    pub(super) fn key(&self, arguments: &[&str], source: &[u8]) -> Option<DxcCacheKey> {
        let mut key = Vec::with_capacity(source.len() + 1024);
        push_field(&mut key, FORMAT_TAG);
        push_field(&mut key, &self.identity);
        key.extend_from_slice(&(arguments.len() as u64).to_le_bytes());
        for argument in arguments {
            push_field(&mut key, argument.as_bytes());
        }
        push_field(&mut key, source);
        sha256(&key).map(DxcCacheKey)
    }

    fn path(&self, key: &DxcCacheKey) -> PathBuf {
        let name = hex(&key.0);
        self.dir.join(&name[..2]).join(alloc::format!("{name}.dxil"))
    }

    /// The DXIL stored under `key`, checked, or `None` (a miss or a rejected entry, counted).
    pub(super) fn load(&self, key: &DxcCacheKey) -> Option<Vec<u8>> {
        let path = self.path(key);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        match Self::check(key, &bytes) {
            Some(payload) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(payload.to_vec())
            }
            None => {
                log::warn!(
                    "DXC cache entry {} is damaged; compiling it again",
                    path.display()
                );
                self.rejected.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// The payload of an entry whose header holds up for `key`.
    fn check<'a>(key: &DxcCacheKey, bytes: &'a [u8]) -> Option<&'a [u8]> {
        if bytes.len() < HEADER_LEN || bytes[..8] != MAGIC || bytes[8..40] != key.0 {
            return None;
        }
        let checksum = &bytes[40..72];
        let length = u64::from_le_bytes(bytes[72..80].try_into().ok()?);
        let payload = &bytes[HEADER_LEN..];
        if payload.len() as u64 != length {
            return None;
        }
        (sha256(payload)?.as_slice() == checksum).then_some(payload)
    }

    /// Writes `payload` under `key`, through a temporary file renamed into place.
    pub(super) fn store(&self, key: &DxcCacheKey, payload: &[u8]) {
        if let Err(error) = self.write(key, payload) {
            log::warn!("could not write a DXC cache entry: {error}");
            self.write_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn write(&self, key: &DxcCacheKey, payload: &[u8]) -> std::io::Result<()> {
        static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);
        let checksum = sha256(payload)
            .ok_or_else(|| std::io::Error::other("BCryptHash failed on the payload"))?;
        let mut bytes = Vec::with_capacity(HEADER_LEN + payload.len());
        bytes.extend_from_slice(&MAGIC);
        bytes.extend_from_slice(&key.0);
        bytes.extend_from_slice(&checksum);
        bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        bytes.extend_from_slice(payload);

        let path = self.path(key);
        let parent = path.parent().expect("an entry has a directory");
        std::fs::create_dir_all(parent)?;
        let temporary = parent.join(alloc::format!(
            "{}.{}.{}.tmp",
            hex(&key.0),
            std::process::id(),
            NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
        ));
        if let Err(error) = std::fs::write(&temporary, &bytes) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&temporary, &path) {
            let _ = std::fs::remove_file(&temporary);
            // Another process wrote the same entry first: what it wrote is what this would
            // have been.
            if Self::check(key, &std::fs::read(&path).unwrap_or_default()).is_some() {
                return Ok(());
            }
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_standard_vector() {
        assert_eq!(
            hex(&sha256(b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn an_entry_is_checked_before_use() {
        let key = DxcCacheKey([7; 32]);
        let payload = b"DXBC not really";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC);
        bytes.extend_from_slice(&key.0);
        bytes.extend_from_slice(&sha256(payload).unwrap());
        bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        bytes.extend_from_slice(payload);
        assert_eq!(DxcCache::check(&key, &bytes), Some(&payload[..]));
        let mut flipped = bytes.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert_eq!(DxcCache::check(&key, &flipped), None);
        assert_eq!(DxcCache::check(&DxcCacheKey([8; 32]), &bytes), None);
        assert_eq!(DxcCache::check(&key, &bytes[..bytes.len() - 1]), None);
    }
}

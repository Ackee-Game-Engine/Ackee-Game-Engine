//! Files read a piece at a time (Phase 39b): what a sound that streams decodes from, so that a
//! long track in a pack never has to be in memory whole.
//!
//! [`crate::open`] hands back a [`Reader`]: a file on the disk, a range of a pack file, or, for
//! a source that can only hand over whole files (an LZ4-compressed pack entry, say), those
//! bytes in memory. The first two hold a fixed buffer's worth at a time whatever the file's
//! size.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

/// Anything a [`Reader`] can read from.
pub trait ReadSeek: Read + Seek + Send + Sync {}

impl<T: Read + Seek + Send + Sync + ?Sized> ReadSeek for T {}

/// How much a pack range check reads at a time.
const CHUNK: usize = 64 * 1024;

/// A file opened to be read in pieces, with its length.
pub struct Reader {
    inner: Box<dyn ReadSeek>,
    len: u64,
    /// Whether the whole file is in memory (a source that could not hand over less).
    in_memory: bool,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("len", &self.len)
            .field("in_memory", &self.in_memory)
            .finish_non_exhaustive()
    }
}

impl Reader {
    /// A reader over bytes already in memory.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self {
            inner: Box::new(io::Cursor::new(bytes)),
            len,
            in_memory: true,
        }
    }

    /// A reader over a file on the disk.
    pub fn from_file(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self {
            inner: Box::new(file),
            len,
            in_memory: false,
        })
    }

    /// A reader over anything seekable of a known length.
    pub fn new(inner: impl ReadSeek + 'static, len: u64) -> Self {
        Self {
            inner: Box::new(inner),
            len,
            in_memory: false,
        }
    }

    /// The file's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether the whole file had to be read into memory to open it.
    pub fn is_in_memory(&self) -> bool {
        self.in_memory
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for Reader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Where a range's bytes are: a pack file shared with the pack (and with every other range
/// open on it), or a pack held in memory.
#[derive(Clone)]
pub(crate) enum Backing {
    File(Arc<Mutex<File>>),
    Memory(Arc<Vec<u8>>),
}

/// `len` bytes of a pack from `start`, read where they are. The file is shared, so each read
/// seeks it to where this range is and reads under its lock.
pub(crate) struct Range {
    backing: Backing,
    start: u64,
    len: u64,
    at: u64,
}

impl Range {
    pub(crate) fn new(backing: Backing, start: u64, len: u64) -> Self {
        Self {
            backing,
            start,
            len,
            at: 0,
        }
    }

    /// Reads the whole range a chunk at a time, folding each chunk into `hash`, and goes back
    /// to its start: a check that never holds more than one chunk.
    pub(crate) fn hash(&mut self, mut hash: impl FnMut(&[u8])) -> io::Result<()> {
        let mut chunk = vec![0u8; CHUNK];
        self.at = 0;
        loop {
            let n = self.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            hash(&chunk[..n]);
        }
        self.at = 0;
        Ok(())
    }
}

impl Read for Range {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.at);
        let n = (buf.len() as u64).min(left) as usize;
        if n == 0 {
            return Ok(0);
        }
        let from = self.start + self.at;
        match &self.backing {
            Backing::File(file) => {
                let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
                file.seek(SeekFrom::Start(from))?;
                file.read_exact(&mut buf[..n])?;
            }
            Backing::Memory(bytes) => {
                let from = from as usize;
                buf[..n].copy_from_slice(&bytes[from..from + n]);
            }
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Range {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let to = match pos {
            SeekFrom::Start(to) => Some(to),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        let to =
            to.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.at = to;
        Ok(to)
    }
}

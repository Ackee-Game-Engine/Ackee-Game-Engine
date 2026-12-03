//! Debug symbols for crash reports (Phase 69d): what a build's PDBs say about themselves, and
//! uploading them to the project's Sentry or GlitchTip.
//!
//! A native crash's minidump names each module it saw by its debug id (the PDB's GUID and age,
//! which the executable also carries), and the service symbolicates the stack with the PDB of
//! that id. [`Pdb`] reads that id, and the functions in a PDB with their addresses, which is
//! all a symbolicator needs to name a frame: [`Pdb::function_at`]. [`upload`] sends PDBs with
//! Sentry's chunked debug-file upload, which sentry.io, a self-hosted Sentry and GlitchTip
//! take: the server's chunk size, the chunks it lacks (named by SHA-1) posted as a multipart
//! form, then an *assemble* request naming each file's chunks, repeated until the server says
//! the file is there. The token is the caller's: `ackee package --upload-symbols` reads it from
//! `SENTRY_AUTH_TOKEN` and never writes it anywhere.
//!
//! The PDB reading here is the part of the MSF and PDB formats a symbolicator needs: the stream
//! directory, the info stream's GUID and age, the DBI stream's modules and section headers,
//! and the procedures (`S_GPROC32`, `S_LPROC32`) and public symbols (`S_PUB32`) in them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

// ----- SHA-1 -------------------------------------------------------------------------------

/// SHA-1 of `data`, which Sentry names chunks and files by. (No crate in the tree has it; it is
/// short, and checked against the standard's vectors below.)
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 20];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Bytes as lower-case hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ----- PDB ---------------------------------------------------------------------------------

const MSF_MAGIC: &[u8; 32] = b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0";

const S_PUB32: u16 = 0x110E;
const S_LPROC32: u16 = 0x110F;
const S_GPROC32: u16 = 0x1110;
const S_LPROC32_ID: u16 = 0x1146;
const S_GPROC32_ID: u16 = 0x1147;

/// A function in a PDB: where it starts, how long it is (0 for a public symbol, whose length the
/// PDB does not give) and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub rva: u32,
    pub len: u32,
    pub name: String,
}

/// What a symbolicator needs from a PDB: its debug id and its functions.
#[derive(Debug, Clone)]
pub struct Pdb {
    pub guid: [u8; 16],
    pub age: u32,
    /// Procedures, by address.
    pub functions: Vec<Function>,
    /// Public symbols, by address: what names an address no procedure covers.
    pub publics: Vec<Function>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// The streams of an MSF file.
struct Msf<'a> {
    data: &'a [u8],
    block_size: usize,
    streams: Vec<(u32, Vec<u32>)>,
}

impl<'a> Msf<'a> {
    fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.get(..32) != Some(&MSF_MAGIC[..]) {
            return Err("not a PDB (no MSF 7.00 header)".into());
        }
        let bad = || "a damaged PDB".to_owned();
        let block_size = u32_at(data, 32).ok_or_else(bad)? as usize;
        if !matches!(block_size, 512 | 1024 | 2048 | 4096 | 8192 | 16384 | 32768) {
            return Err(bad());
        }
        let directory_bytes = u32_at(data, 44).ok_or_else(bad)? as usize;
        let map_block = u32_at(data, 52).ok_or_else(bad)? as usize;
        let directory_blocks = directory_bytes.div_ceil(block_size);
        let map = data
            .get(map_block * block_size..map_block * block_size + directory_blocks * 4)
            .ok_or_else(bad)?;
        let mut directory = Vec::with_capacity(directory_bytes);
        for i in 0..directory_blocks {
            let block = u32_at(map, i * 4).ok_or_else(bad)? as usize;
            directory.extend_from_slice(
                data.get(block * block_size..(block + 1) * block_size)
                    .ok_or_else(bad)?,
            );
        }
        directory.truncate(directory_bytes);
        let count = u32_at(&directory, 0).ok_or_else(bad)? as usize;
        let sizes: Vec<u32> = (0..count)
            .map(|i| u32_at(&directory, 4 + i * 4).ok_or_else(bad))
            .collect::<Result<_, _>>()?;
        let mut at = 4 + count * 4;
        let mut streams = Vec::with_capacity(count);
        for size in sizes {
            // A deleted stream's size is all ones and it has no blocks.
            let size = if size == u32::MAX { 0 } else { size };
            let blocks = (size as usize).div_ceil(block_size);
            let list = (0..blocks)
                .map(|i| u32_at(&directory, at + i * 4).ok_or_else(bad))
                .collect::<Result<Vec<u32>, _>>()?;
            at += blocks * 4;
            streams.push((size, list));
        }
        Ok(Self {
            data,
            block_size,
            streams,
        })
    }

    fn stream(&self, index: usize) -> Option<Vec<u8>> {
        let (size, blocks) = self.streams.get(index)?;
        let mut out = Vec::with_capacity(*size as usize);
        for &block in blocks {
            let start = block as usize * self.block_size;
            out.extend_from_slice(self.data.get(start..start + self.block_size)?);
        }
        out.truncate(*size as usize);
        Some(out)
    }
}

/// The procedures and public symbols in a run of symbol records.
fn read_symbols(
    records: &[u8],
    sections: &[u32],
    functions: &mut Vec<Function>,
    publics: &mut Vec<Function>,
) {
    let rva = |segment: u16, offset: u32| {
        let index = usize::from(segment).checked_sub(1)?;
        Some(sections.get(index)?.wrapping_add(offset))
    };
    let mut at = 0;
    while let Some(len) = u16_at(records, at) {
        let len = usize::from(len);
        let Some(record) = records.get(at + 2..at + 2 + len) else {
            break;
        };
        at += 2 + len;
        let Some(kind) = u16_at(record, 0) else {
            continue;
        };
        let body = &record[2..];
        match kind {
            S_GPROC32 | S_LPROC32 | S_GPROC32_ID | S_LPROC32_ID => {
                // parent, end, next, length, debug start, debug end, type, offset, segment,
                // flags, name.
                let (Some(length), Some(offset), Some(segment)) =
                    (u32_at(body, 12), u32_at(body, 28), u16_at(body, 32))
                else {
                    continue;
                };
                if let Some(rva) = rva(segment, offset) {
                    functions.push(Function {
                        rva,
                        len: length,
                        name: cstr(body.get(35..).unwrap_or_default()),
                    });
                }
            }
            S_PUB32 => {
                // flags, offset, segment, name.
                let (Some(offset), Some(segment)) = (u32_at(body, 4), u16_at(body, 8)) else {
                    continue;
                };
                if let Some(rva) = rva(segment, offset) {
                    publics.push(Function {
                        rva,
                        len: 0,
                        name: cstr(body.get(10..).unwrap_or_default()),
                    });
                }
            }
            _ => {}
        }
    }
}

impl Pdb {
    /// Reads a PDB's debug id and functions.
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        let msf = Msf::parse(data)?;
        let bad = || "a damaged PDB".to_owned();
        let info = msf.stream(1).ok_or_else(bad)?;
        let age = u32_at(&info, 8).ok_or_else(bad)?;
        let guid: [u8; 16] = info.get(12..28).ok_or_else(bad)?.try_into().expect("16");
        let dbi = msf.stream(3).ok_or_else(bad)?;
        // The DBI header (64 bytes) and the sizes of the substreams that follow it.
        let symbol_stream = u16_at(&dbi, 20).ok_or_else(bad)?;
        let sizes: Vec<usize> = (0..6)
            .map(|i| u32_at(&dbi, 24 + i * 4).map(|n| n as usize).ok_or_else(bad))
            .collect::<Result<_, _>>()?;
        let (modules_size, contributions, section_map, sources, type_servers) =
            (sizes[0], sizes[1], sizes[2], sizes[3], sizes[4]);
        let optional_size = u32_at(&dbi, 48).ok_or_else(bad)? as usize;
        let ec_size = u32_at(&dbi, 52).ok_or_else(bad)? as usize;
        let modules = dbi.get(64..64 + modules_size).ok_or_else(bad)?;
        let optional_at =
            64 + modules_size + contributions + section_map + sources + type_servers + ec_size;
        let optional = dbi
            .get(optional_at..optional_at + optional_size)
            .ok_or_else(bad)?;
        // The optional debug header's sixth entry: the section headers' stream.
        let sections_stream = u16_at(optional, 10).ok_or_else(bad)?;
        let sections: Vec<u32> = match msf.stream(usize::from(sections_stream)) {
            Some(headers) => headers
                .as_chunks::<40>()
                .0
                .iter()
                .map(|header| u32_at(header, 12).unwrap_or(0))
                .collect(),
            None => Vec::new(),
        };
        let mut functions = Vec::new();
        let mut publics = Vec::new();
        // Each module's stream: a four-byte signature, then its symbols.
        let mut at = 0;
        while at + 64 <= modules.len() {
            let stream = u16_at(modules, at + 34).ok_or_else(bad)?;
            let symbols = u32_at(modules, at + 36).ok_or_else(bad)? as usize;
            let mut end = at + 64;
            for _ in 0..2 {
                // The module's name and its object file's.
                end += modules[end..]
                    .iter()
                    .position(|&b| b == 0)
                    .ok_or_else(bad)?
                    + 1;
            }
            at = end.next_multiple_of(4);
            if stream != u16::MAX
                && symbols > 4
                && let Some(data) = msf.stream(usize::from(stream))
                && let Some(records) = data.get(4..symbols)
            {
                read_symbols(records, &sections, &mut functions, &mut publics);
            }
        }
        if symbol_stream != u16::MAX
            && let Some(records) = msf.stream(usize::from(symbol_stream))
        {
            read_symbols(&records, &sections, &mut functions, &mut publics);
        }
        functions.sort_by_key(|f| f.rva);
        publics.sort_by_key(|f| f.rva);
        Ok(Self {
            guid,
            age,
            functions,
            publics,
        })
    }

    /// Reads the PDB at `path`.
    pub fn read(path: &Path) -> Result<Self, String> {
        let data =
            std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::parse(&data).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    /// The debug id as Sentry and minidumps write it: the GUID (its first three fields little
    /// endian, as Windows stores them), a dash and the age in hexadecimal.
    pub fn debug_id(&self) -> String {
        debug_id(&self.guid, self.age)
    }

    /// The function at `rva`: the procedure that covers it, or else the nearest public symbol
    /// before it.
    pub fn function_at(&self, rva: u32) -> Option<&Function> {
        let covering = self
            .functions
            .iter()
            .rev()
            .find(|f| f.rva <= rva && rva < f.rva.saturating_add(f.len.max(1)));
        covering.or_else(|| self.publics.iter().rev().find(|f| f.rva <= rva))
    }
}

/// A debug id from a GUID as stored on Windows and an age.
pub fn debug_id(guid: &[u8; 16], age: u32) -> String {
    let d1 = u32::from_le_bytes(guid[0..4].try_into().expect("4"));
    let d2 = u16::from_le_bytes(guid[4..6].try_into().expect("2"));
    let d3 = u16::from_le_bytes(guid[6..8].try_into().expect("2"));
    format!(
        "{d1:08x}-{d2:04x}-{d3:04x}-{}-{}-{age:x}",
        hex(&guid[8..10]),
        hex(&guid[10..16])
    )
}

// ----- Mach-O (macOS) ----------------------------------------------------------------------

/// A 64-bit little-endian Mach-O file's magic number (`MH_MAGIC_64`): every Apple silicon
/// executable and library.
const MH_MAGIC_64: u32 = 0xFEED_FACF;
/// The load command that carries the binary's UUID.
const LC_UUID: u32 = 0x1B;

/// The debug id of a Mach-O binary, which is how a minidump names a macOS module and how Sentry
/// matches the file that symbolicates it: the `LC_UUID` load command's UUID, written as one.
/// A release build keeps its symbol table, so the binary itself is the Mac's counterpart of a
/// PDB with its public symbols. `None` for anything else.
pub fn macho_uuid(data: &[u8]) -> Option<String> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if u32_at(0)? != MH_MAGIC_64 {
        return None;
    }
    let commands = u32_at(16)?;
    // The 64-bit header is 32 bytes; the load commands follow it.
    let mut at = 32usize;
    for _ in 0..commands {
        let (cmd, size) = (u32_at(at)?, u32_at(at + 4)? as usize);
        if cmd == LC_UUID {
            let uuid = data.get(at + 8..at + 24)?;
            return Some(format!(
                "{}-{}-{}-{}-{}",
                hex(&uuid[0..4]),
                hex(&uuid[4..6]),
                hex(&uuid[6..8]),
                hex(&uuid[8..10]),
                hex(&uuid[10..16])
            ));
        }
        if size < 8 {
            return None;
        }
        at = at.checked_add(size)?;
    }
    None
}

/// The debug id of a debug file of either kind: a PDB's GUID and age, or a Mach-O's UUID.
pub fn debug_file_id(data: &[u8]) -> Result<String, String> {
    match macho_uuid(data) {
        Some(id) => Ok(id),
        None => Pdb::parse(data).map(|pdb| pdb.debug_id()),
    }
}

// ----- Uploading ---------------------------------------------------------------------------

/// Where a game's symbols go: a Sentry or GlitchTip, its organization and project, and a token
/// allowed to upload to it.
#[derive(Clone)]
pub struct SymbolServer {
    /// `https://sentry.io`, or a self-hosted Sentry's or GlitchTip's address.
    pub url: String,
    pub org: String,
    pub project: String,
    pub token: String,
}

impl std::fmt::Debug for SymbolServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The token stays out of logs.
        f.debug_struct("SymbolServer")
            .field("url", &self.url)
            .field("org", &self.org)
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

/// What [`upload`] sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uploaded {
    /// Each file uploaded, with its debug id.
    pub files: Vec<(PathBuf, String)>,
    /// Chunks the server lacked and was sent.
    pub chunks_sent: usize,
}

/// The server's chunk-upload settings.
struct ChunkOptions {
    url: String,
    chunk_size: usize,
    chunks_per_request: usize,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(format!("ackee/{}", crate::ENGINE_VERSION))
        .build()
        .into()
}

fn read_json(response: ureq::http::Response<ureq::Body>) -> Result<serde_json::Value, String> {
    let text = response
        .into_body()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Uploads `pdbs` to `server`, each under the debug id it carries.
pub fn upload(server: &SymbolServer, pdbs: &[PathBuf]) -> Result<Uploaded, String> {
    let agent = agent();
    let base = server.url.trim_end_matches('/');
    let auth = format!("Bearer {}", server.token);
    let options_url = format!("{base}/api/0/organizations/{}/chunk-upload/", server.org);
    let options = read_json(
        agent
            .get(&options_url)
            .header("Authorization", &auth)
            .call()
            .map_err(|e| format!("{options_url}: {e}"))?,
    )?;
    let options = ChunkOptions {
        url: options["url"]
            .as_str()
            .map_or_else(|| options_url.clone(), str::to_owned),
        chunk_size: options["chunkSize"]
            .as_u64()
            .filter(|&n| n > 0)
            .unwrap_or(8 << 20) as usize,
        chunks_per_request: options["chunksPerRequest"]
            .as_u64()
            .filter(|&n| n > 0)
            .unwrap_or(64) as usize,
    };
    let assemble_url = format!(
        "{base}/api/0/projects/{}/{}/files/difs/assemble/",
        server.org, server.project
    );
    let mut uploaded = Uploaded::default();
    for path in pdbs {
        let data =
            std::fs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let id = debug_file_id(&data).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let chunks: Vec<&[u8]> = data.chunks(options.chunk_size).collect();
        let checksums: Vec<String> = chunks.iter().map(|chunk| hex(&sha1(chunk))).collect();
        let checksum = hex(&sha1(&data));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let request = serde_json::json!({
            &checksum: { "name": name, "debug_id": id, "chunks": checksums },
        });
        // Ask, send what is missing, and ask again until the server has the file.
        let mut sent_missing = false;
        for _ in 0..30 {
            let answer = read_json(
                agent
                    .post(&assemble_url)
                    .header("Authorization", &auth)
                    .header("Content-Type", "application/json")
                    .send(request.to_string().as_bytes())
                    .map_err(|e| format!("{assemble_url}: {e}"))?,
            )?;
            let file = &answer[&checksum];
            let state = file["state"].as_str().unwrap_or("error");
            let missing: Vec<String> = file["missingChunks"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|c| Some(c.as_str()?.to_owned()))
                        .collect()
                })
                .unwrap_or_default();
            match state {
                "ok" => break,
                "error" => {
                    return Err(format!(
                        "{} was refused: {}",
                        path.display(),
                        file["detail"].as_str().unwrap_or("no reason given")
                    ));
                }
                _ if !missing.is_empty() && !sent_missing => {
                    let wanted: Vec<(&str, &[u8])> = checksums
                        .iter()
                        .zip(&chunks)
                        .filter(|(sum, _)| missing.contains(sum))
                        .map(|(sum, chunk)| (sum.as_str(), *chunk))
                        .collect();
                    for batch in wanted.chunks(options.chunks_per_request) {
                        send_chunks(&agent, &options.url, &auth, batch)?;
                        uploaded.chunks_sent += batch.len();
                    }
                    sent_missing = true;
                }
                // Created or assembling: the server is putting it together.
                _ => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        uploaded.files.push((path.clone(), id));
    }
    Ok(uploaded)
}

/// Posts chunks as one multipart form, each a `file` part named by its SHA-1.
fn send_chunks(
    agent: &ureq::Agent,
    url: &str,
    auth: &str,
    chunks: &[(&str, &[u8])],
) -> Result<(), String> {
    let boundary = format!("ackee-{}", hex(&sha1(url.as_bytes()))[..16].to_owned());
    let mut body = Vec::new();
    for (name, chunk) in chunks {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(chunk);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    agent
        .post(url)
        .header("Authorization", auth)
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map(|_| ())
        .map_err(|e| format!("{url}: {e}"))
}

/// The debug ids of the files a directory of kept symbols holds, by file: what `ackee package`
/// kept (`target/symbols/<game>/<time>/`).
pub fn pdbs_in(dir: &Path) -> Result<BTreeMap<PathBuf, String>, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
    let mut found = BTreeMap::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdb"))
        {
            let id = Pdb::read(&path)?.debug_id();
            found.insert(path, id);
        } else if cfg!(target_os = "macos") && path.is_file() {
            // On macOS the kept binaries are the debug files (see [`macho_uuid`]).
            let data = std::fs::read(&path)
                .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
            if let Some(id) = macho_uuid(&data) {
                found.insert(path, id);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Mach-O header with two load commands, the second the UUID.
    #[test]
    fn a_mach_o_binary_is_named_by_its_uuid() {
        let mut data = Vec::new();
        for word in [MH_MAGIC_64, 0x0100_000C, 0, 6, 2, 40, 0, 0] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        // Some other command of 16 bytes, then LC_UUID of 24.
        for word in [0x32u32, 16, 0, 0] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        data.extend_from_slice(&LC_UUID.to_le_bytes());
        data.extend_from_slice(&24u32.to_le_bytes());
        data.extend_from_slice(&[
            0x6F, 0xAE, 0x9C, 0xD9, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0, 0x01, 0x02,
            0x03, 0x04,
        ]);
        assert_eq!(
            macho_uuid(&data).as_deref(),
            Some("6fae9cd9-1234-5678-9abc-def001020304")
        );
        assert_eq!(
            debug_file_id(&data).unwrap(),
            "6fae9cd9-1234-5678-9abc-def001020304"
        );
        assert_eq!(macho_uuid(b"MZ not a mach-o file"), None);
        // A command that claims to be shorter than its own header ends the walk.
        let mut broken = data.clone();
        broken[36..40].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(macho_uuid(&broken), None);
    }

    #[test]
    fn sha1_matches_the_standards_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(&sha1(&million)),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn debug_ids_are_written_as_windows_stores_guids() {
        let guid = [
            0x78, 0x56, 0x34, 0x12, 0xbc, 0x9a, 0xf0, 0xde, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
            0xcd, 0xef,
        ];
        assert_eq!(debug_id(&guid, 3), "12345678-9abc-def0-0123-456789abcdef-3");
    }

    #[test]
    fn what_is_not_a_pdb_says_so() {
        assert!(
            Pdb::parse(b"MZ not a pdb")
                .unwrap_err()
                .contains("not a PDB")
        );
        let mut header = MSF_MAGIC.to_vec();
        header.extend_from_slice(&[0; 32]);
        assert!(Pdb::parse(&header).is_err());
    }

    /// This test binary's own PDB, where the build left one (MSVC targets): its id is the one the
    /// executable names, and it knows this very function.
    #[test]
    fn a_real_pdb_names_its_functions() {
        let exe = std::env::current_exe().unwrap();
        let pdb = exe.with_extension("pdb");
        if !pdb.is_file() {
            eprintln!("skipped: no PDB beside {}", exe.display());
            return;
        }
        let parsed = Pdb::read(&pdb).unwrap();
        assert!(parsed.age > 0);
        assert!(!parsed.functions.is_empty() || !parsed.publics.is_empty());
        let me = parsed
            .functions
            .iter()
            .chain(&parsed.publics)
            .find(|f| f.name.contains("a_real_pdb_names_its_functions"));
        let me = me.expect("this test is in its own PDB");
        let found = parsed.function_at(me.rva + 1).unwrap();
        assert!(
            found.name.contains("a_real_pdb_names_its_functions"),
            "{found:?}"
        );
    }
}

//! Phase 69d: a crash from a build stamped with a build id symbolicates against the symbols
//! uploaded for it. The symbols go to a stand-in for Sentry's debug-file service (no real
//! endpoint and no real credentials), as `ackee package --upload-symbols` sends them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A stand-in for Sentry's debug-file service: the chunk-upload settings, chunks posted as a
/// multipart form, and the assemble request, as sentry.io and GlitchTip answer them. What it
/// assembles it keeps by the debug id it reads from the PDB itself.
mod mock_sentry {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use ackee_engine::report::symbols::{Pdb, hex, sha1};

    pub const TOKEN: &str = "test-token-not-a-secret";

    #[derive(Default)]
    pub struct Store {
        chunks: HashMap<String, Vec<u8>>,
        /// Assembled files by debug id.
        pub files: HashMap<String, Pdb>,
        /// Requests refused for a wrong token.
        pub unauthorized: usize,
    }

    /// Starts the stand-in: its address and what it holds.
    pub fn start() -> (String, Arc<Mutex<Store>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let store: Arc<Mutex<Store>> = Arc::default();
        let (shared, url) = (store.clone(), base.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.is_empty() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let path = parts.next().unwrap_or_default().to_owned();
                let mut headers = HashMap::new();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let header = header.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    let (name, value) = header.split_once(':').unwrap();
                    headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
                }
                let length: usize = headers
                    .get("content-length")
                    .map_or(0, |v| v.parse().unwrap());
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let (status, answer) = answer(&shared, &url, &method, &path, &headers, &body);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (base, store)
    }

    fn answer(
        store: &Mutex<Store>,
        base: &str,
        method: &str,
        path: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
    ) -> (u16, String) {
        let mut store = store.lock().unwrap();
        if headers.get("authorization").map(String::as_str)
            != Some(format!("Bearer {TOKEN}").as_str())
        {
            store.unauthorized += 1;
            return (401, "{\"detail\":\"bad token\"}".into());
        }
        match (method, path) {
            ("GET", "/api/0/organizations/ackee/chunk-upload/") => (
                200,
                serde_json::json!({
                    "url": format!("{base}/api/0/organizations/ackee/chunk-upload/"),
                    // Small, so a PDB goes up in many chunks over several requests.
                    "chunkSize": 4 << 20,
                    "chunksPerRequest": 8,
                    "hashAlgorithm": "sha1",
                    "compression": [],
                })
                .to_string(),
            ),
            ("POST", "/api/0/organizations/ackee/chunk-upload/") => {
                let boundary = headers["content-type"]
                    .split("boundary=")
                    .nth(1)
                    .unwrap()
                    .to_owned();
                for (name, data) in multipart(body, &boundary) {
                    assert_eq!(hex(&sha1(&data)), name, "a chunk is named by its SHA-1");
                    store.chunks.insert(name, data);
                }
                (200, "{}".into())
            }
            ("POST", "/api/0/projects/ackee/game/files/difs/assemble/") => {
                let request: serde_json::Value = serde_json::from_slice(body).unwrap();
                let mut out = serde_json::Map::new();
                for (checksum, file) in request.as_object().unwrap() {
                    let chunks: Vec<String> = file["chunks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| c.as_str().unwrap().to_owned())
                        .collect();
                    let missing: Vec<&String> = chunks
                        .iter()
                        .filter(|c| !store.chunks.contains_key(*c))
                        .collect();
                    if !missing.is_empty() {
                        out.insert(
                            checksum.clone(),
                            serde_json::json!({ "state": "not_found", "missingChunks": missing }),
                        );
                        continue;
                    }
                    let data: Vec<u8> = chunks
                        .iter()
                        .flat_map(|c| store.chunks[c].clone())
                        .collect();
                    assert_eq!(&hex(&sha1(&data)), checksum, "the file reassembles whole");
                    let pdb = Pdb::parse(&data).expect("the upload is a PDB");
                    assert_eq!(file["debug_id"].as_str(), Some(pdb.debug_id().as_str()));
                    store.files.insert(pdb.debug_id(), pdb);
                    out.insert(checksum.clone(), serde_json::json!({ "state": "ok" }));
                }
                (200, serde_json::Value::Object(out).to_string())
            }
            _ => (404, "{}".into()),
        }
    }

    /// The parts of a multipart form: each one's file name and bytes.
    fn multipart(body: &[u8], boundary: &str) -> Vec<(String, Vec<u8>)> {
        let marker = format!("--{boundary}");
        let mut parts = Vec::new();
        let mut rest = body;
        while let Some(start) = find(rest, marker.as_bytes()) {
            rest = &rest[start + marker.len()..];
            if rest.starts_with(b"--") {
                break;
            }
            let Some(header_end) = find(rest, b"\r\n\r\n") else {
                break;
            };
            let header = String::from_utf8_lossy(&rest[..header_end]).into_owned();
            let content = &rest[header_end + 4..];
            let Some(end) = find(content, format!("\r\n{marker}").as_bytes()) else {
                break;
            };
            let name = header
                .split("filename=\"")
                .nth(1)
                .and_then(|n| n.split('"').next())
                .unwrap_or_default()
                .to_owned();
            parts.push((name, content[..end].to_vec()));
            rest = &content[end + 2..];
        }
        parts
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }
}

/// The one crash directory under `crashes`, once its report is there: the native monitor is
/// another process and may still be writing when the game's own process has gone.
fn native_report(saves: &Path) -> PathBuf {
    let started = Instant::now();
    loop {
        let found = std::fs::read_dir(saves.join("crashes"))
            .ok()
            .and_then(|mut entries| entries.next())
            .and_then(Result::ok)
            .map(|entry| entry.path())
            .filter(|dir| dir.join("report.json").is_file() && dir.join("minidump.dmp").is_file());
        if let Some(dir) = found {
            return dir;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "no report under {}",
            saves.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A native crash in a build stamped with a build id, its symbols uploaded to the stand-in the
/// way `ackee package --upload-symbols` uploads them: the report carries the build id, and the
/// faulting address in the minidump's module resolves, through the PDB the stand-in assembled
/// from chunks, to the function that faulted.
#[test]
fn a_crash_from_a_stamped_build_symbolicates_against_the_uploaded_symbols() {
    use ackee_engine::report::symbols::{SymbolServer, upload};

    let player = PathBuf::from(env!("CARGO_BIN_EXE_ackee_player"));
    let pdb = player.with_extension("pdb");
    if !pdb.is_file() {
        eprintln!(
            "skipped: no PDB beside {} (not an MSVC build)",
            player.display()
        );
        return;
    }
    // The symbols go up first.
    let (url, store) = mock_sentry::start();
    let server = SymbolServer {
        url,
        org: "ackee".into(),
        project: "game".into(),
        token: mock_sentry::TOKEN.into(),
    };
    let uploaded = upload(&server, std::slice::from_ref(&pdb)).expect("the symbols upload");
    assert_eq!(uploaded.files.len(), 1);
    assert!(uploaded.chunks_sent >= 1);
    let again = upload(&server, std::slice::from_ref(&pdb)).unwrap();
    assert_eq!(
        again.chunks_sent, 0,
        "nothing the server holds is sent twice"
    );
    let wrong = SymbolServer {
        token: "wrong".into(),
        ..server.clone()
    };
    assert!(upload(&wrong, std::slice::from_ref(&pdb)).is_err());
    assert_eq!(store.lock().unwrap().unauthorized, 1);
    assert!(
        !format!("{server:?}").contains(mock_sentry::TOKEN),
        "the token stays out of logs"
    );

    // The stamped build crashes.
    let saves = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("player-crash-stamped");
    let _ = std::fs::remove_dir_all(&saves);
    let output = Command::new(&player)
        .args([
            "--crash-test",
            "native",
            "--title",
            "Stamped",
            "--build-id",
            "stamped-20261026T120000",
            "--save-dir",
        ])
        .arg(&saves)
        .output()
        .expect("the player runs");
    assert!(!output.status.success());
    let dir = native_report(&saves);
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["game"]["build"], "stamped-20261026T120000");

    // The stand-in symbolicates the fault: its address, in the module the minidump names by
    // debug id, against the PDB of that id.
    use minidump::Module as _;
    let dump = minidump::Minidump::read_path(dir.join("minidump.dmp")).unwrap();
    let exception: minidump::MinidumpException = dump.get_stream().unwrap();
    let modules: minidump::MinidumpModuleList = dump.get_stream().unwrap();
    let address = exception.raw.exception_record.exception_address;
    let module = modules
        .module_at_address(address)
        .expect("the fault is in a module");
    assert!(
        module.code_file().ends_with("ackee_player.exe"),
        "{}",
        module.code_file()
    );
    let id = module
        .debug_identifier()
        .expect("a debug id")
        .to_string()
        .to_lowercase();
    let store = store.lock().unwrap();
    let symbols = store
        .files
        .get(&id)
        .unwrap_or_else(|| panic!("no symbols for {id}: {:?}", store.files.keys()));
    let rva = u32::try_from(address - module.base_address()).unwrap();
    let function = symbols
        .function_at(rva)
        .expect("the address names a function");
    eprintln!(
        "symbolicated 0x{address:x} (+0x{rva:x}) to {}",
        function.name
    );
    assert!(
        function.name.contains("crash_for_test"),
        "the fault is in the crash test: {}",
        function.name
    );
}

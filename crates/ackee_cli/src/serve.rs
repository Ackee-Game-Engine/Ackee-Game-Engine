//! `ackee serve`: a static server for a web build, on the developer's machine.
//!
//! A web build cannot be opened from the file system -- modules, `fetch` and WebGPU all need an
//! origin -- so it needs a server even to try it locally. This is that server and nothing more:
//! it serves one directory, with the media types a wasm page needs (`application/wasm` above
//! all, since browsers refuse to instantiate a module served as anything else).
//!
//! With `--watch` it re-packages the game when a source file changes, so a reload shows the
//! change. It polls modification times between requests rather than taking a file-watching
//! dependency: a developer reloading a page is not a workload that needs inotify.
//!
//! It is a development tool. It serves one directory to one machine, refuses paths that leave
//! that directory, and is not meant to face a network.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The media type for a served file. A browser instantiates a wasm module only when it arrives
/// as `application/wasm`, and treats a script as a module only when it is JavaScript.
fn media_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "toml" | "txt" | "ron" => "text/plain; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "wav" => "audio/wav",
        // `.ackpak` and anything else: bytes.
        _ => "application/octet-stream",
    }
}

/// What to serve, and what to rebuild.
pub struct Options {
    /// The directory to serve.
    pub dir: PathBuf,
    pub address: SocketAddr,
    /// Re-package before serving a request, when something under this directory changed.
    pub watch: Option<PathBuf>,
    /// Runs the packaging step again. Errors are reported and the old build stays up.
    pub rebuild: Box<dyn Fn() -> Result<(), String>>,
}

/// Serves until interrupted.
pub fn run(options: &Options) -> Result<(), String> {
    let listener = TcpListener::bind(options.address)
        .map_err(|e| format!("cannot listen on {}: {e}", options.address))?;
    let address = listener
        .local_addr()
        .map_err(|e| format!("cannot read the server address: {e}"))?;
    println!("serving {} at http://{address}/", options.dir.display());
    if options.watch.is_some() {
        println!("watching for changes; reload the page to pick them up");
    }
    println!("press Ctrl+C to stop");

    let mut newest = options.watch.as_deref().and_then(newest_modification);
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("connection failed: {error}");
                continue;
            }
        };
        if let Some(watched) = options.watch.as_deref() {
            let current = newest_modification(watched);
            if current != newest {
                newest = current;
                println!("changes found; re-packaging");
                if let Err(error) = (options.rebuild)() {
                    eprintln!("error: {error}");
                }
            }
        }
        if let Err(error) = serve_one(&mut stream, &options.dir) {
            eprintln!("request failed: {error}");
        }
    }
    Ok(())
}

/// Reads one request and answers it.
fn serve_one(stream: &mut TcpStream, root: &Path) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    // Headers are not used, but the request has to be drained before answering.
    let mut line = String::new();
    while reader.read_line(&mut line)? > 2 {
        line.clear();
    }

    let target = request.split_whitespace().nth(1).unwrap_or("/");
    let method = request.split_whitespace().next().unwrap_or("GET");
    if method != "GET" && method != "HEAD" {
        return respond(
            stream,
            405,
            "text/plain; charset=utf-8",
            b"method not allowed",
        );
    }
    let Some(path) = resolve(root, target) else {
        return respond(stream, 403, "text/plain; charset=utf-8", b"forbidden");
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            println!("  {} {} ({} bytes)", method, target, bytes.len());
            respond(stream, 200, media_type(&path), &bytes)
        }
        Err(_) => {
            println!("  {method} {target} -> 404");
            respond(stream, 404, "text/plain; charset=utf-8", b"not found")
        }
    }
}

/// The file a request names, or `None` if it would leave the served directory.
fn resolve(root: &Path, target: &str) -> Option<PathBuf> {
    let target = target.split(['?', '#']).next().unwrap_or("/");
    let target = percent_decode(target);
    let relative = target.trim_start_matches('/');
    let relative = if relative.is_empty() {
        "index.html"
    } else {
        relative
    };
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            // A request never climbs out of the directory being served.
            ".." => return None,
            part if part.contains('\\') => return None,
            part => path.push(part),
        }
    }
    Some(path)
}

/// Decodes `%20` and friends. Anything that is not valid UTF-8 stays as it was.
fn percent_decode(target: &str) -> String {
    let bytes = target.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(byte) = hex {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| target.to_owned())
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    media_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {media_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

/// The newest modification time under `dir`, ignoring build directories (which change as a
/// result of the rebuild, not as a reason for one).
fn newest_modification(dir: &Path) -> Option<SystemTime> {
    fn walk(dir: &Path, newest: &mut Option<SystemTime>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || name == "target"
                || name == "dist"
                || name.starts_with("build-")
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(&path, newest);
            } else if let Ok(modified) = entry.metadata().and_then(|m| m.modified())
                && newest.is_none_or(|current| modified > current)
            {
                *newest = Some(modified);
            }
        }
    }
    let mut newest = None;
    walk(dir, &mut newest);
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_is_served_as_wasm() {
        assert_eq!(media_type(Path::new("game_bg.wasm")), "application/wasm");
        assert_eq!(
            media_type(Path::new("game.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            media_type(Path::new("game.ackpak")),
            "application/octet-stream"
        );
    }

    #[test]
    fn requests_cannot_leave_the_served_directory() {
        let root = Path::new("/srv/game");
        assert_eq!(resolve(root, "/"), Some(root.join("index.html")));
        assert_eq!(resolve(root, "/game.js?v=2"), Some(root.join("game.js")));
        assert_eq!(
            resolve(root, "/my%20game.ackpak"),
            Some(root.join("my game.ackpak"))
        );
        assert_eq!(resolve(root, "/../../etc/passwd"), None);
        assert_eq!(resolve(root, "/a/../../b"), None);
        assert_eq!(resolve(root, "/..%2fetc"), None);
    }
}

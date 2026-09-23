//! The source hash a settings file records, to notice a changed source without trusting
//! modification times (which a checkout, a copy or a sync all rewrite).

use std::path::Path;

use crate::ImportError;

/// FNV-1a over the bytes, as sixteen hex digits. Not cryptographic: it only has to tell one
/// version of a file from the next.
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The hash a settings file records for a source: [`hash_bytes`], except that a text format
/// (OBJ, MTL, a `.gltf`'s JSON) is hashed with its line endings as line feeds. Git on Windows
/// rewrites those on checkout, and a source that only changed its line endings has not
/// changed: the model it makes is the same.
pub fn hash_source(path: &Path, bytes: &[u8]) -> String {
    let text = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["obj", "mtl", "gltf"].contains(&e.to_ascii_lowercase().as_str()));
    if !text || !bytes.contains(&b'\r') {
        return hash_bytes(bytes);
    }
    let mut normalised = Vec::with_capacity(bytes.len());
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            continue;
        }
        normalised.push(byte);
    }
    hash_bytes(&normalised)
}

/// [`hash_source`] of a file.
pub fn hash_file(path: &Path) -> Result<String, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    Ok(hash_source(path, &bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_do_not_change_a_text_source() {
        let unix = hash_source(Path::new("a.obj"), b"v 0 0 0\nv 1 0 0\n");
        let windows = hash_source(Path::new("a.obj"), b"v 0 0 0\r\nv 1 0 0\r\n");
        assert_eq!(unix, windows);
        // A binary format's bytes are its bytes.
        assert_ne!(
            hash_source(Path::new("a.glb"), b"\r\n"),
            hash_source(Path::new("a.glb"), b"\n")
        );
    }

    #[test]
    fn known_values() {
        assert_eq!(hash_bytes(b""), "cbf29ce484222325");
        assert_eq!(hash_bytes(b"a"), "af63dc4c8601ec8c");
    }
}

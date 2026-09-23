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

/// [`hash_bytes`] of a file.
pub fn hash_file(path: &Path) -> Result<String, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    Ok(hash_bytes(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(hash_bytes(b""), "cbf29ce484222325");
        assert_eq!(hash_bytes(b"a"), "af63dc4c8601ec8c");
    }
}

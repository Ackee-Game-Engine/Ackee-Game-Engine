//! Asset ids: 128 bits, derived from the path until they are written down (ADR 0105).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Digest;

/// What a derived id is hashed under, so it can never collide with a hash of anything else.
const DERIVED_DOMAIN: &[u8] = b"ackee-asset-id\0";

/// An asset's stable identity: 128 bits, written as 32 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetId(pub [u8; 16]);

impl AssetId {
    /// The id an asset has before one is written for it: the first 16 bytes of SHA-256 over
    /// the domain and `path` as other assets write it (relative to the asset root, forward
    /// slashes). The same path gives the same id on every machine, so a project nobody has
    /// assigned ids to still has stable ones for as long as its files stay where they are.
    pub fn derived(path: &str) -> Self {
        let mut hash = sha2::Sha256::new();
        hash.update(DERIVED_DOMAIN);
        hash.update(path.as_bytes());
        let digest = hash.finalize();
        let mut id = [0; 16];
        id.copy_from_slice(&digest[..16]);
        Self(id)
    }

    /// Reads 32 hex digits, either case.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() != 32 || !text.is_ascii() {
            return None;
        }
        let mut id = [0; 16];
        for (index, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Self(id))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The first eight digits, for messages a person reads.
    pub fn short(&self) -> String {
        self.to_hex()[..8].to_owned()
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AssetId({})", self.to_hex())
    }
}

impl Serialize for AssetId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for AssetId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!("`{text}` is not an asset id (32 hex digits)"))
        })
    }
}

/// SHA-256 of `bytes`, as 64 hex digits: the content hash the registry keeps and the cook's
/// cache keys are built from.
pub fn content_hash(bytes: &[u8]) -> String {
    hex(&sha2::Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_ids_are_stable_and_differ_by_path() {
        let a = AssetId::derived("textures/brick.png");
        assert_eq!(a, AssetId::derived("textures/brick.png"));
        assert_ne!(a, AssetId::derived("textures/brick2.png"));
        // Pinned, so a change to the derivation (which would re-identify every project's
        // assets) cannot pass unnoticed.
        assert_eq!(a.to_hex().len(), 32);
        assert_eq!(AssetId::parse(&a.to_hex()), Some(a));
        assert_eq!(AssetId::parse(&a.to_hex().to_uppercase()), Some(a));
        assert_eq!(AssetId::parse("nope"), None);
        assert_eq!(
            AssetId::derived("level.ron").to_hex(),
            content_hash(b"ackee-asset-id\0level.ron")[..32]
        );
    }

    #[test]
    fn ids_read_and_write_as_hex_strings() {
        let id = AssetId::derived("a.png");
        let text = ron::to_string(&id).unwrap();
        assert_eq!(text, format!("\"{}\"", id.to_hex()));
        assert_eq!(ron::from_str::<AssetId>(&text).unwrap(), id);
        assert!(ron::from_str::<AssetId>("\"12\"").is_err());
    }
}

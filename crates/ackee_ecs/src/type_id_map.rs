//! A map keyed by [`TypeId`] that hashes in one move.
//!
//! A `TypeId` is already a hash: the standard library hashes one by writing its low 64 bits
//! with `write_u64` and nothing else. Running that through SipHash again was the single
//! largest cost of every typed `get`, `has` and `resource` lookup -- around 15 ns of a 36 ns
//! transform read through the module ABI, paid by every language on every engine call. This
//! hasher keeps the bits as they are.

use std::any::TypeId;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type TypeIdMap<V> = HashMap<TypeId, V, BuildHasherDefault<TypeIdHasher>>;

/// Keeps the last integer written; `TypeId` writes exactly one.
#[derive(Default)]
pub(crate) struct TypeIdHasher(u64);

impl Hasher for TypeIdHasher {
    fn write(&mut self, bytes: &[u8]) {
        // Not what `TypeId` does today; mixed in anyway so the map stays correct (only slower)
        // if that ever changes.
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = self.0.rotate_left(31) ^ u64::from_le_bytes(word);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }

    fn write_u128(&mut self, n: u128) {
        self.0 = (n as u64) ^ ((n >> 64) as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    #[test]
    fn a_type_id_hashes_to_its_own_bits_and_the_map_works() {
        let build = BuildHasherDefault::<TypeIdHasher>::default();
        let mut direct = TypeIdHasher::default();
        TypeId::of::<u8>().hash(&mut direct);
        assert_eq!(build.hash_one(TypeId::of::<u8>()), direct.finish());
        assert_ne!(
            build.hash_one(TypeId::of::<u8>()),
            build.hash_one(TypeId::of::<u16>())
        );
        let mut map = TypeIdMap::<&str>::default();
        map.insert(TypeId::of::<u8>(), "u8");
        map.insert(TypeId::of::<String>(), "String");
        assert_eq!(map.get(&TypeId::of::<u8>()), Some(&"u8"));
        assert_eq!(map.get(&TypeId::of::<String>()), Some(&"String"));
        assert_eq!(map.get(&TypeId::of::<u16>()), None);
    }
}

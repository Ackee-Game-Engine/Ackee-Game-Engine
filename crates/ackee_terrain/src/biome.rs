//! A terrain's biome map (Phase 51e): which biome each part of the ground is in.
//!
//! Stored beside the manifest as `<name>.biome`: the magic `ACKTBIOM`, a version, the map's
//! width and depth in samples, how many height samples apart its samples are, then one byte a
//! sample, rows along +Z from the −Z edge. The biome names are the manifest's `biomes`.

use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"ACKTBIOM";
const VERSION: u32 = 1;

/// A biome index per sample over the whole terrain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiomeMap {
    pub width: u32,
    pub depth: u32,
    /// Height samples between biome samples.
    pub step: u32,
    pub data: Vec<u8>,
}

impl BiomeMap {
    /// A map for a terrain of `tiles`, one sample every `step` height samples, all biome 0.
    pub fn new(tiles: (u32, u32), step: u32) -> Self {
        let samples = |t: u32| t * crate::CELL_RESOLUTION / step + 1;
        let (width, depth) = (samples(tiles.0), samples(tiles.1));
        Self {
            width,
            depth,
            step,
            data: vec![0; (width * depth) as usize],
        }
    }

    pub fn get(&self, x: u32, z: u32) -> u8 {
        self.data[(z.min(self.depth - 1) * self.width + x.min(self.width - 1)) as usize]
    }

    pub fn set(&mut self, x: u32, z: u32, biome: u8) {
        self.data[(z * self.width + x) as usize] = biome;
    }

    /// The biome nearest a point in height samples of the whole grid (fractional).
    pub fn at_sample(&self, gx: f32, gz: f32) -> u8 {
        let s = self.step as f32;
        self.get(
            (gx / s).round().max(0.0) as u32,
            (gz / s).round().max(0.0) as u32,
        )
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + self.data.len());
        out.extend_from_slice(MAGIC);
        for v in [VERSION, self.width, self.depth, self.step] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.data);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.get(..8) != Some(MAGIC.as_slice()) || bytes.len() < 24 {
            return Err("not a biome map".into());
        }
        let word = |i: usize| {
            u32::from_le_bytes(bytes[8 + i * 4..12 + i * 4].try_into().expect("four bytes"))
        };
        if word(0) != VERSION {
            return Err(format!("biome map version {} is not supported", word(0)));
        }
        let (width, depth, step) = (word(1), word(2), word(3));
        let data = bytes[24..].to_vec();
        if data.len() != (width as usize) * (depth as usize) || step == 0 {
            return Err("a biome map's size does not match its samples".into());
        }
        Ok(Self {
            width,
            depth,
            step,
            data,
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes =
            ackee_vfs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::decode(&bytes).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.encode())
    }
}

/// Where a terrain's biome map lives: `<name>.biome` beside `<name>.terrain.ron`.
pub fn biome_path(manifest: &Path) -> PathBuf {
    let tiles = crate::manifest::tile_dir(manifest);
    let name = tiles
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches("_tiles").to_owned())
        .unwrap_or_default();
    tiles.with_file_name(format!("{name}.biome"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biome_maps_round_trip() {
        let mut map = BiomeMap::new((2, 1), 4);
        assert_eq!((map.width, map.depth), (129, 65));
        map.set(10, 3, 2);
        assert_eq!(BiomeMap::decode(&map.encode()).unwrap(), map);
        assert_eq!(map.at_sample(40.0, 12.0), 2);
        assert_eq!(
            biome_path(Path::new("a/vale.terrain.ron")),
            Path::new("a/vale.biome")
        );
    }
}

//! The `*.terrain.ron` manifest: the tile grid, the splat layers and each tile's content hash.
//!
//! ```ron
//! (
//!     version: 1,
//!     tiles: (2, 2),
//!     layers: [
//!         (name: "grass", albedo: (0.2, 0.4, 0.1)),
//!         (name: "rock"),
//!     ],
//!     hashes: [
//!         "8f3a0c1d2e4b5a69",
//!         ...
//!     ],
//! )
//! ```
//!
//! Tiles live beside the manifest in a directory named after it: `island.terrain.ron` keeps
//! tile `(x, z)` in `island_tiles/<x>_<z>.tile`. `hashes` lists every tile's
//! [`ackee_vfs::content_hash`] row by row (`z`, then `x`), so the manifest's own hash covers
//! the whole terrain and matches the pack entries the tiles are cooked into.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::TerrainError;
use crate::tile::MAX_LAYERS;

/// The manifest format version this build reads and writes.
pub const MANIFEST_VERSION: u32 = 1;
/// Tiles along each side of a terrain, at most.
pub const MAX_TILES: u32 = 64;
/// The manifest file suffix.
pub const MANIFEST_SUFFIX: &str = ".terrain.ron";
/// The tile file extension.
pub const TILE_EXTENSION: &str = "tile";

/// A terrain manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainManifest {
    pub version: u32,
    /// Tiles along X and along Z.
    pub tiles: (u32, u32),
    /// Splat layers, in weight-channel order (up to eight).
    pub layers: Vec<TerrainLayer>,
    /// Each tile's content hash, row by row.
    #[serde(with = "hex_hashes")]
    pub hashes: Vec<u64>,
}

/// A splat layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainLayer {
    /// Unique within the terrain; gameplay code tells surfaces apart by it (footsteps).
    pub name: String,
    /// Linear RGB albedo.
    #[serde(default = "default_albedo")]
    pub albedo: [f32; 3],
    #[serde(default = "default_roughness")]
    pub roughness: f32,
}

fn default_albedo() -> [f32; 3] {
    [0.5, 0.5, 0.5]
}

fn default_roughness() -> f32 {
    0.9
}

impl TerrainLayer {
    /// A grey layer.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            albedo: default_albedo(),
            roughness: default_roughness(),
        }
    }

    /// The layer with another albedo.
    pub fn with_albedo(self, albedo: [f32; 3]) -> Self {
        Self { albedo, ..self }
    }
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

impl TerrainManifest {
    /// A manifest for a grid of tiles whose hashes are not known yet (zero).
    pub fn new(tiles: (u32, u32), layers: Vec<TerrainLayer>) -> Self {
        Self {
            version: MANIFEST_VERSION,
            tiles,
            layers,
            hashes: vec![0; (tiles.0 * tiles.1) as usize],
        }
    }

    /// Reads and validates a manifest.
    pub fn load(path: &Path) -> Result<Self, TerrainError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| TerrainError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Parses and validates manifest text. `path` is only used in errors.
    pub fn parse(text: &str, path: &Path) -> Result<Self, TerrainError> {
        let parse_error = |e: ron::error::SpannedError| TerrainError::Parse {
            path: path.into(),
            message: e.to_string(),
        };
        // The version first, so a newer file is refused by its version rather than by a field
        // this build doesn't know.
        let VersionOnly { version } = ron::from_str(text).map_err(parse_error)?;
        if version != MANIFEST_VERSION {
            return Err(TerrainError::Invalid {
                path: path.into(),
                message: format!(
                    "terrain manifest version {version} is not supported (expected {MANIFEST_VERSION})"
                ),
            });
        }
        let manifest: Self = ron::from_str(text).map_err(parse_error)?;
        manifest
            .validate()
            .map_err(|message| TerrainError::Invalid {
                path: path.into(),
                message,
            })?;
        Ok(manifest)
    }

    /// Checks the grid size, the layers and the hash count.
    pub fn validate(&self) -> Result<(), String> {
        let (x, z) = self.tiles;
        if !(1..=MAX_TILES).contains(&x) || !(1..=MAX_TILES).contains(&z) {
            return Err(format!(
                "a terrain has 1 to {MAX_TILES} tiles along each side, not {x} × {z}"
            ));
        }
        if self.layers.is_empty() || self.layers.len() > MAX_LAYERS {
            return Err(format!(
                "a terrain has 1 to {MAX_LAYERS} layers, not {}",
                self.layers.len()
            ));
        }
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.name.trim().is_empty() {
                return Err(format!("layer {i} has no name"));
            }
            if self.layers[..i].iter().any(|l| l.name == layer.name) {
                return Err(format!("two layers are named `{}`", layer.name));
            }
        }
        let expected = (x * z) as usize;
        if self.hashes.len() != expected {
            return Err(format!(
                "{} tile hashes are listed, but {x} × {z} tiles need {expected}",
                self.hashes.len()
            ));
        }
        Ok(())
    }

    /// How many tiles the terrain has.
    pub fn tile_count(&self) -> usize {
        (self.tiles.0 * self.tiles.1) as usize
    }

    /// The index of tile `(x, z)` in [`hashes`](Self::hashes).
    pub fn tile_index(&self, x: u32, z: u32) -> usize {
        assert!(
            x < self.tiles.0 && z < self.tiles.1,
            "tile ({x}, {z}) is outside the {} × {} terrain",
            self.tiles.0,
            self.tiles.1
        );
        (z * self.tiles.0 + x) as usize
    }

    /// Every tile coordinate, row by row.
    pub fn tile_coords(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (width, depth) = self.tiles;
        (0..depth).flat_map(move |z| (0..width).map(move |x| (x, z)))
    }

    /// The index of a layer by name.
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|l| l.name == name)
    }

    /// The manifest text in its canonical layout: one layer and one hash per line, `\n` line
    /// ends. Saving the same terrain twice gives the same bytes.
    pub fn to_ron(&self) -> String {
        let mut out = String::new();
        out.push_str("(\n");
        out.push_str(&format!("    version: {},\n", self.version));
        out.push_str(&format!(
            "    tiles: ({}, {}),\n",
            self.tiles.0, self.tiles.1
        ));
        out.push_str("    layers: [\n");
        for layer in &self.layers {
            let mut fields = format!("name: {}", ron_text(&layer.name));
            if layer.albedo != default_albedo() {
                let [r, g, b] = layer.albedo.map(|c| ron_text(&c));
                fields.push_str(&format!(", albedo: ({r}, {g}, {b})"));
            }
            if layer.roughness != default_roughness() {
                fields.push_str(&format!(", roughness: {}", ron_text(&layer.roughness)));
            }
            out.push_str(&format!("        ({fields}),\n"));
        }
        out.push_str("    ],\n");
        out.push_str("    hashes: [\n");
        for hash in &self.hashes {
            out.push_str(&format!("        \"{hash:016x}\",\n"));
        }
        out.push_str("    ],\n");
        out.push_str(")\n");
        out
    }

    /// A hash of the whole terrain: its grid, layers and every tile's content. Two terrains
    /// with the same hash have the same data.
    pub fn content_hash(&self) -> u64 {
        ackee_vfs::content_hash(self.to_ron().as_bytes())
    }
}

/// The file of tile `(x, z)` of the terrain whose manifest is at `manifest`.
pub fn tile_path(manifest: &Path, x: u32, z: u32) -> PathBuf {
    tile_dir(manifest).join(format!("{x}_{z}.{TILE_EXTENSION}"))
}

/// The directory holding a terrain's tiles: `<name>_tiles` beside `<name>.terrain.ron`.
pub fn tile_dir(manifest: &Path) -> PathBuf {
    let file = manifest
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = file
        .strip_suffix(MANIFEST_SUFFIX)
        .or_else(|| file.strip_suffix(".ron"))
        .unwrap_or(&file);
    manifest.with_file_name(format!("{stem}_tiles"))
}

fn ron_text<T: Serialize>(value: &T) -> String {
    ron::to_string(value).expect("terrain manifest values always serialize")
}

mod hex_hashes {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(hashes: &[u64], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(hashes.iter().map(|h| format!("{h:016x}")))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u64>, D::Error> {
        Vec::<String>::deserialize(deserializer)?
            .iter()
            .map(|text| {
                if text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
                    u64::from_str_radix(text, 16).map_err(D::Error::custom)
                } else {
                    Err(D::Error::custom(format!(
                        "`{text}` is not a tile hash (16 hexadecimal digits)"
                    )))
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> TerrainManifest {
        let mut manifest = TerrainManifest::new(
            (2, 1),
            vec![
                TerrainLayer::new("grass"),
                TerrainLayer::new("rock \"cliff\""),
            ],
        );
        manifest.hashes = vec![0x0123_4567_89ab_cdef, u64::MAX];
        manifest
    }

    #[test]
    fn canonical_text_round_trips() {
        let manifest = manifest();
        let text = manifest.to_ron();
        assert_eq!(
            text,
            "(\n    version: 1,\n    tiles: (2, 1),\n    layers: [\n        (name: \"grass\"),\n        (name: \"rock \\\"cliff\\\"\"),\n    ],\n    hashes: [\n        \"0123456789abcdef\",\n        \"ffffffffffffffff\",\n    ],\n)\n"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        assert_eq!(back.to_ron(), text);

        // Layer looks are written only when they aren't the grey default.
        let mut manifest = manifest;
        manifest.layers[0] = TerrainLayer::new("grass").with_albedo([0.25, 0.5, 0.125]);
        manifest.layers[1].roughness = 0.5;
        let text = manifest.to_ron();
        assert!(
            text.contains("(name: \"grass\", albedo: (0.25, 0.5, 0.125)),\n"),
            "{text}"
        );
        assert!(
            text.contains("\\\"cliff\\\"\", roughness: 0.5),\n"),
            "{text}"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
    }

    #[test]
    fn validation() {
        let path = Path::new("bad.terrain.ron");
        let error = |text: &str| TerrainManifest::parse(text, path).unwrap_err().to_string();
        assert!(
            error("(version: 2, tiles: (1, 1), layers: [], hashes: [], future: 3)")
                .contains("version 2 is not supported")
        );
        assert!(
            error("(version: 1, tiles: (0, 1), layers: [(name: \"a\")], hashes: [])")
                .contains("not 0 × 1")
        );
        assert!(
            error("(version: 1, tiles: (65, 1), layers: [(name: \"a\")], hashes: [])")
                .contains("1 to 64 tiles")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [], hashes: [\"0000000000000000\"])")
                .contains("1 to 8 layers")
        );
        assert!(
            error(
                "(version: 1, tiles: (1, 1), layers: [(name: \"a\"), (name: \"a\")], hashes: [\"0000000000000000\"])"
            )
            .contains("two layers are named `a`")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \" \")], hashes: [\"0000000000000000\"])")
                .contains("layer 0 has no name")
        );
        assert!(
            error("(version: 1, tiles: (2, 1), layers: [(name: \"a\")], hashes: [\"0000000000000000\"])")
                .contains("1 tile hashes are listed, but 2 × 1 tiles need 2")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \"a\")], hashes: [\"xyz\"])")
                .contains("`xyz` is not a tile hash")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \"a\")], hashes: [\"0000000000000000\"], extra: 1)")
                .contains("extra")
        );
        assert!(error("(tiles: (1, 1))").contains("version"));
    }

    #[test]
    fn tile_files_sit_beside_the_manifest() {
        let manifest = Path::new("terrain/island.terrain.ron");
        assert_eq!(
            tile_path(manifest, 3, 7),
            Path::new("terrain/island_tiles/3_7.tile")
        );
        assert_eq!(tile_dir(Path::new("plain.ron")), Path::new("plain_tiles"));
        let manifest = self::manifest();
        assert_eq!(manifest.tile_coords().collect::<Vec<_>>(), [(0, 0), (1, 0)]);
        assert_eq!(manifest.tile_index(1, 0), 1);
        assert_eq!(manifest.layer_index("grass"), Some(0));
        assert_ne!(
            manifest.content_hash(),
            TerrainManifest::new((2, 1), vec![]).content_hash()
        );
    }
}

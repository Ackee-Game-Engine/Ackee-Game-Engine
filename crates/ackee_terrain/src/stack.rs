//! Terrain layer stacks (Phase 51a): the edits a terrain is made of, kept apart so any of them
//! can be changed later.
//!
//! A manifest may carry a `stack`: layers applied in order, bottom first, each a hand-painted
//! delta, a generator graph, a spline or a set of painting rules, with a blend mode and an
//! opacity. The tiles are then the stack's evaluation (`ackee_terragen::stack`), rebuilt for the
//! regions a change touches. A terrain without a stack is its tiles, as it always was.
//!
//! Painted deltas are stored by content: `<name>_layers/<hash>.delta` beside the manifest, one
//! file per tile a layer touches, and the layer lists `(tile, hash)` pairs. A stroke writes new
//! files and changes the list, so the stack value alone says what the terrain is, and undoing
//! a stroke is putting the old value back.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tile::{MAX_LAYERS, VERTEX_RESOLUTION};

/// How a layer's heights combine with the stack below it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StackBlend {
    /// Raises the ground by the layer's height.
    Add,
    /// Lowers it.
    Subtract,
    /// The higher of the two.
    Max,
    /// The lower of the two.
    Min,
    /// Replaces it, weighted by the layer's coverage.
    #[default]
    Alpha,
}

impl StackBlend {
    pub const ALL: [Self; 5] = [Self::Add, Self::Subtract, Self::Max, Self::Min, Self::Alpha];

    pub fn label(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Max => "Max",
            Self::Min => "Min",
            Self::Alpha => "Alpha",
        }
    }

    /// `below` combined with `value`, at `weight` (coverage times opacity, 0 to 1).
    pub fn apply(self, below: f32, value: f32, weight: f32) -> f32 {
        match self {
            Self::Add => below + value * weight,
            Self::Subtract => below - value * weight,
            Self::Max => below + (below.max(value) - below) * weight,
            Self::Min => below + (below.min(value) - below) * weight,
            Self::Alpha => below + (value - below) * weight,
        }
    }
}

/// One painted tile of a layer: which tile, and the hash its delta file is named by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaintedTile {
    pub tile: (u32, u32),
    /// The delta's content hash, 16 hex digits.
    pub delta: String,
}

/// What a layer is made of. Files are named relative to the manifest's directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StackSource {
    /// Painted by hand: a delta per tile it touches.
    Paint { tiles: Vec<PaintedTile> },
    /// A `*.terraingen.ron` graph's outputs.
    Generator { graph: String },
    /// A `*.spline.ron`: roads, paths, rivers and ridges.
    Spline { spline: String },
    /// A `*.rules.ron`: splat layers painted by slope, height and the other masks.
    Rules { rules: String },
    /// A `*.scatter.ron`: trees written into the tiles (props and runtime layers are placed
    /// elsewhere). Its heights and splat are nothing, so its blend and opacity do not apply.
    Scatter { scatter: String },
    /// A `*.water.ron` lake, river or pool (Phase 52a), carving its bed and shore. `offset` is
    /// where the body's origin is, in metres from the terrain's −X −Z corner (Y above its base).
    Water {
        body: String,
        #[serde(default)]
        offset: [f32; 3],
    },
}

fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.0
}

/// A layer of the stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StackLayer {
    pub name: String,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub blend: StackBlend,
    pub source: StackSource,
}

impl StackLayer {
    /// An empty paint layer.
    pub fn paint(name: impl Into<String>, blend: StackBlend) -> Self {
        Self {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend,
            source: StackSource::Paint { tiles: Vec::new() },
        }
    }

    /// The delta hash a paint layer has for a tile.
    pub fn painted(&self, tile: (u32, u32)) -> Option<&str> {
        match &self.source {
            StackSource::Paint { tiles } => tiles
                .iter()
                .find(|t| t.tile == tile)
                .map(|t| t.delta.as_str()),
            _ => None,
        }
    }

    /// Records a tile's delta (replacing the one it had), keeping the list sorted by tile.
    pub fn set_painted(&mut self, tile: (u32, u32), delta: Option<String>) {
        if let StackSource::Paint { tiles } = &mut self.source {
            tiles.retain(|t| t.tile != tile);
            if let Some(delta) = delta {
                tiles.push(PaintedTile { tile, delta });
            }
            tiles.sort_by_key(|t| (t.tile.1, t.tile.0));
        }
    }

    /// One line of RON, as the manifest writes it.
    pub fn to_ron(&self) -> String {
        ron::to_string(self).expect("a stack layer serializes")
    }
}

const VERTICES: usize = (VERTEX_RESOLUTION * VERTEX_RESOLUTION) as usize;
const MAGIC: &[u8; 8] = b"ACKTDLTA";
const VERSION: u32 = 1;

/// One tile of a painted layer. Samples are normalized heights (0 to 1 over the terrain's
/// range) and splat weights (0 to 1); NaN marks a sample the layer leaves alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Delta {
    /// The layer's height at each vertex, or NaN.
    pub heights: Vec<f32>,
    /// Splat paint: a layer index and its weight at each vertex (NaN or 0 for none).
    pub splat: Vec<(u8, Vec<f32>)>,
}

impl Default for Delta {
    fn default() -> Self {
        Self {
            heights: vec![f32::NAN; VERTICES],
            splat: Vec::new(),
        }
    }
}

impl Delta {
    pub fn index(column: u32, row: u32) -> usize {
        (row * VERTEX_RESOLUTION + column) as usize
    }

    /// Whether it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.heights.iter().all(|h| h.is_nan())
            && self
                .splat
                .iter()
                .all(|(_, w)| w.iter().all(|v| v.is_nan() || *v == 0.0))
    }

    /// The weights of a splat layer, made if missing.
    pub fn splat_mut(&mut self, layer: u8) -> &mut Vec<f32> {
        let at = match self.splat.iter().position(|(l, _)| *l == layer) {
            Some(at) => at,
            None => {
                self.splat.push((layer, vec![f32::NAN; VERTICES]));
                self.splat.sort_by_key(|(l, _)| *l);
                self.splat
                    .iter()
                    .position(|(l, _)| *l == layer)
                    .expect("pushed")
            }
        };
        &mut self.splat[at].1
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + VERTICES * 4 * (1 + self.splat.len()));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.push(self.splat.len() as u8);
        for h in &self.heights {
            out.extend_from_slice(&h.to_bits().to_le_bytes());
        }
        for (layer, weights) in &self.splat {
            out.push(*layer);
            for w in weights {
                out.extend_from_slice(&w.to_bits().to_le_bytes());
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let read_floats = |at: usize| -> Result<Vec<f32>, String> {
            let slice = bytes
                .get(at..at + VERTICES * 4)
                .ok_or("a terrain delta is cut short")?;
            Ok(slice
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_bits(u32::from_le_bytes(*b)))
                .collect())
        };
        if bytes.get(..8) != Some(MAGIC.as_slice()) {
            return Err("not a terrain delta".into());
        }
        let version = u32::from_le_bytes(bytes[8..12].try_into().map_err(|_| "cut short")?);
        if version != VERSION {
            return Err(format!("terrain delta version {version} is not supported"));
        }
        let layers = *bytes.get(12).ok_or("a terrain delta is cut short")? as usize;
        let mut at = 13;
        let heights = read_floats(at)?;
        at += VERTICES * 4;
        let mut splat = Vec::with_capacity(layers);
        for _ in 0..layers {
            let layer = *bytes.get(at).ok_or("a terrain delta is cut short")?;
            if usize::from(layer) >= MAX_LAYERS {
                return Err(format!("a terrain delta paints layer {layer}"));
            }
            splat.push((layer, read_floats(at + 1)?));
            at += 1 + VERTICES * 4;
        }
        Ok(Self { heights, splat })
    }

    /// The hash its file is named by.
    pub fn hash(&self) -> String {
        format!("{:016x}", ackee_vfs::content_hash(&self.encode()))
    }
}

/// The directory a terrain's painted deltas live in: `<name>_layers` beside the manifest.
pub fn delta_dir(manifest: &Path) -> PathBuf {
    let tiles = crate::manifest::tile_dir(manifest);
    let name = tiles
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches("_tiles").to_owned())
        .unwrap_or_default();
    tiles.with_file_name(format!("{name}_layers"))
}

/// The file of a delta with this hash.
pub fn delta_path(manifest: &Path, hash: &str) -> PathBuf {
    delta_dir(manifest).join(format!("{hash}.delta"))
}

/// Writes a delta (if no file with its hash is there yet) and returns its hash.
pub fn save_delta(manifest: &Path, delta: &Delta) -> std::io::Result<String> {
    let hash = delta.hash();
    let path = delta_path(manifest, &hash);
    if !path.is_file() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, delta.encode())?;
    }
    Ok(hash)
}

/// Reads the delta with this hash.
pub fn load_delta(manifest: &Path, hash: &str) -> Result<Delta, String> {
    let path = delta_path(manifest, hash);
    let bytes =
        ackee_vfs::read(&path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    Delta::decode(&bytes).map_err(|e| format!("`{}`: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_round_trip_and_hash_by_content() {
        let mut delta = Delta::default();
        delta.heights[Delta::index(3, 4)] = 0.25;
        delta.splat_mut(2)[Delta::index(5, 5)] = 1.0;
        let back = Delta::decode(&delta.encode()).unwrap();
        assert_eq!(back.encode(), delta.encode());
        assert_eq!(back.hash(), delta.hash());
        assert!(!delta.is_empty());
        assert!(Delta::default().is_empty());
    }

    #[test]
    fn blend_modes_combine_as_named() {
        assert_eq!(StackBlend::Add.apply(0.5, 0.25, 1.0), 0.75);
        assert_eq!(StackBlend::Subtract.apply(0.5, 0.25, 0.5), 0.375);
        assert_eq!(StackBlend::Max.apply(0.5, 0.25, 1.0), 0.5);
        assert_eq!(StackBlend::Min.apply(0.5, 0.25, 1.0), 0.25);
        assert_eq!(StackBlend::Alpha.apply(0.5, 0.25, 0.0), 0.5);
    }

    #[test]
    fn layers_write_one_line_of_ron() {
        let mut layer = StackLayer::paint("Sculpt", StackBlend::Add);
        layer.set_painted((1, 0), Some("00000000000000ff".into()));
        layer.set_painted((0, 0), Some("00000000000000aa".into()));
        let text = layer.to_ron();
        assert!(!text.contains('\n'));
        let back: StackLayer = ron::from_str(&text).unwrap();
        assert_eq!(back, layer);
        assert_eq!(back.painted((0, 0)), Some("00000000000000aa"));
        assert_eq!(
            delta_dir(Path::new("t/island.terrain.ron")),
            Path::new("t/island_layers")
        );
    }
}

//! Evaluating a terrain's layer stack into its tiles (Phase 51a).
//!
//! Each tile starts flat at 0, painted with layer 0, and every visible layer is applied in
//! order: its heights by its blend mode at its opacity, its splat paint over what is below.
//! Holes, trees and (unless a generator gives it) foliage density are kept from the tile as it
//! was, since they are not part of any layer. The result depends only on the stack and the
//! files it names, so evaluating twice gives the same bytes, and hiding a layer then showing
//! it again gives back the tiles it had.
//!
//! **No seams.** A tile is evaluated over itself plus the margin its rules need (a slope reads
//! the samples either side), and every layer gives the same value at a sample whichever tile
//! asks: generators through [`crate::eval`], splines and water by where a sample is, and paint
//! from the tile that owns the sample (on a shared edge, the −X or −Z one). Neighbouring tiles
//! therefore meet exactly and nothing is stitched.
//!
//! **Partial rebuilds.** [`StackContext::changed_tiles`] works out which tiles a change of the
//! stack (or of a file it names) can reach, so the editor rebuilds those alone.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_terrain::stack::{Delta, StackBlend, StackLayer, StackSource, load_delta, save_delta};
use ackee_terrain::{
    BiomeMap, CELL_RESOLUTION, MAX_LAYERS, TerrainAsset, TileData, VERTEX_RESOLUTION,
};
use rayon::prelude::*;

use crate::eval::Prepared;
use crate::field::{Field, Rect};
use crate::graph::{Graph, Images};
use crate::rules::{Ground, Rules};
use crate::spline::{Frame, Spline};

const N: usize = VERTEX_RESOLUTION as usize;

/// A tile (and its margin) mid-evaluation.
#[derive(Debug, Clone)]
pub struct Working {
    pub height: Field,
    /// Splat weights, eight a sample.
    pub splat: Vec<[f32; MAX_LAYERS]>,
    pub density: Option<Field>,
    /// Biome indices, from a generator's biome output.
    pub biome: Option<Field>,
    /// How much water gathers, from a generator's flow output.
    pub flow: Option<Field>,
}

impl Working {
    fn new(rect: Rect) -> Self {
        let mut first = [0.0; MAX_LAYERS];
        first[0] = 1.0;
        Self {
            height: Field::over(rect, 0.0),
            splat: vec![first; rect.width * rect.height],
            density: None,
            biome: None,
            flow: None,
        }
    }

    /// Heights blended in at a weight per sample.
    fn blend(&mut self, mode: StackBlend, values: &Field, weight: impl Fn(usize) -> f32) {
        for (i, h) in self.height.data.iter_mut().enumerate() {
            let w = weight(i);
            if w > 0.0 {
                *h = mode.apply(*h, values.data[i], w);
            }
        }
    }

    /// A splat layer painted over what is below at a weight per sample.
    fn paint(&mut self, layer: usize, weight: impl Fn(usize) -> f32) {
        if layer >= MAX_LAYERS {
            return;
        }
        for (i, weights) in self.splat.iter_mut().enumerate() {
            let a = weight(i).clamp(0.0, 1.0);
            if a > 0.0 {
                weights.iter_mut().for_each(|w| *w *= 1.0 - a);
                weights[layer] += a;
            }
        }
    }

    /// Just the samples of `rect`, which it covers.
    fn window(self, rect: Rect) -> Working {
        if self.height.rect() == rect {
            return self;
        }
        let from = self.height.rect();
        let mut splat = Vec::with_capacity(rect.width * rect.height);
        for row in 0..rect.height {
            let start = (rect.z - from.z) as usize + row;
            let at = start * from.width + (rect.x - from.x) as usize;
            splat.extend_from_slice(&self.splat[at..at + rect.width]);
        }
        Working {
            height: self.height.window(rect),
            splat,
            density: self.density.map(|f| f.window(rect)),
            biome: self.biome.map(|f| f.window(rect)),
            flow: self.flow.map(|f| f.window(rect)),
        }
    }

    /// Into tile data (it must be one tile's samples), keeping `keep`'s holes, trees and
    /// density.
    pub fn into_tile(self, keep: &TileData) -> TileData {
        assert_eq!(
            (self.height.width, self.height.height),
            (N, N),
            "a tile's samples"
        );
        let mut tile = keep.clone();
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let i = Delta::index(column, row);
                tile.set_height(column, row, crate::quantize(self.height.data[i]));
                tile.set_splat(column, row, quantize_weights(&self.splat[i]));
                if let Some(density) = &self.density
                    && column < CELL_RESOLUTION
                    && row < CELL_RESOLUTION
                {
                    tile.set_density(
                        column,
                        row,
                        (density.data[i].clamp(0.0, 1.0) * 255.0).round() as u8,
                    );
                }
            }
        }
        tile
    }
}

/// Weights as bytes summing to 255: each rounded, the difference going to the heaviest.
pub fn quantize_weights(weights: &[f32; MAX_LAYERS]) -> [u8; MAX_LAYERS] {
    let total: f32 = weights.iter().map(|w| w.max(0.0)).sum();
    if total <= 0.0 {
        let mut out = [0; MAX_LAYERS];
        out[0] = 255;
        return out;
    }
    let mut out = weights.map(|w| (w.max(0.0) / total * 255.0).round() as i32);
    let used: i32 = out.iter().sum();
    let heaviest = (0..MAX_LAYERS)
        .max_by(|&a, &b| weights[a].total_cmp(&weights[b]).then(b.cmp(&a)))
        .expect("eight layers");
    out[heaviest] += 255 - used;
    out.map(|w| w.clamp(0, 255) as u8)
}

/// Which tile owns a sample of the whole grid along one axis: on a shared edge, the lower.
fn owner(sample: i64, count: u32) -> (u32, u32) {
    let cell = i64::from(CELL_RESOLUTION);
    let tile = if sample <= 0 {
        0
    } else {
        ((sample - 1) / cell).min(i64::from(count) - 1)
    };
    (tile as u32, (sample - tile * cell) as u32)
}

/// A file the stack names and its text as last read.
#[derive(Debug, Clone)]
struct Source<T> {
    text: String,
    value: T,
}

/// A stack's sources, read once: graphs, splines, rules and stamp images by file name, the
/// graphs prepared (their water routed) the first time a rebuild needs them.
#[derive(Debug)]
pub struct StackContext {
    manifest: PathBuf,
    tiles: (u32, u32),
    pub frame: Frame,
    /// Metres along X.
    pub world_size: f32,
    graphs: HashMap<String, Source<Graph>>,
    prepared: HashMap<String, Arc<Prepared>>,
    splines: HashMap<String, Source<Spline>>,
    rules: HashMap<String, Source<Rules>>,
    scatters: HashMap<String, Source<crate::scatter::Scatter>>,
    waters: HashMap<String, Source<ackee_water::WaterBody>>,
    images: Arc<Images>,
    deltas: Mutex<HashMap<String, Arc<Delta>>>,
    /// The terrain's biome map: as last written beside the manifest, then as rebuilds left it.
    pub biome: Option<BiomeMap>,
}

fn read(path: &Path) -> Result<String, String> {
    ackee_vfs::read_to_string(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))
}

/// What a set of tiles to rebuild is: some, or every one.
pub type Tiles = Option<BTreeSet<(u32, u32)>>;

/// Adds `more` to `into` (either being every tile makes it every tile).
pub fn union_tiles(into: &mut Tiles, more: Tiles) {
    match (into.as_mut(), more) {
        (Some(set), Some(more)) => set.extend(more),
        _ => *into = None,
    }
}

impl StackContext {
    /// Reads every file the stack names, beside the manifest at `manifest`. `world_size` and
    /// `height_range` are the terrain's (its component's `world_size` and `height_scale`).
    pub fn load(
        manifest: &Path,
        stack: &[StackLayer],
        tiles: (u32, u32),
        world_size: f32,
        height_range: f32,
    ) -> Result<Self, String> {
        let mut context = Self {
            manifest: manifest.to_owned(),
            tiles,
            frame: Frame {
                spacing: world_size / (tiles.0 * CELL_RESOLUTION) as f32,
                height_range,
            },
            world_size,
            graphs: HashMap::new(),
            prepared: HashMap::new(),
            splines: HashMap::new(),
            rules: HashMap::new(),
            scatters: HashMap::new(),
            waters: HashMap::new(),
            images: Arc::new(Images::new()),
            deltas: Mutex::new(HashMap::new()),
            biome: BiomeMap::load(&ackee_terrain::biome_path(manifest)).ok(),
        };
        context.refresh(stack)?;
        Ok(context)
    }

    /// Reads again every file the stack names, keeping what has not changed (a graph's routed
    /// water among it). Returns the tiles the changed files can reach.
    pub fn refresh(&mut self, stack: &[StackLayer]) -> Result<Tiles, String> {
        let dir = self.manifest.parent().unwrap_or(Path::new("")).to_owned();
        let mut touched: Tiles = Some(BTreeSet::new());
        for layer in stack {
            match &layer.source {
                StackSource::Paint { .. } => {}
                StackSource::Generator { graph } => {
                    let text = read(&dir.join(graph))?;
                    if self.graphs.get(graph).is_some_and(|s| s.text == text) {
                        continue;
                    }
                    let parsed = Graph::parse(&text).map_err(|e| format!("`{graph}`: {e}"))?;
                    if parsed.tiles != self.tiles {
                        return Err(format!(
                            "`{graph}` makes {:?} tiles; the terrain has {:?}",
                            parsed.tiles, self.tiles
                        ));
                    }
                    let mut images = (*self.images).clone();
                    images.extend(crate::stamp_images(&parsed, &dir)?);
                    self.images = Arc::new(images);
                    self.prepared.remove(graph);
                    if self.graphs.contains_key(graph) {
                        touched = None;
                    }
                    self.graphs.insert(
                        graph.clone(),
                        Source {
                            text,
                            value: parsed,
                        },
                    );
                }
                StackSource::Spline { spline } => {
                    let text = read(&dir.join(spline))?;
                    if self.splines.get(spline).is_some_and(|s| s.text == text) {
                        continue;
                    }
                    let parsed = Spline::parse(&text).map_err(|e| format!("`{spline}`: {e}"))?;
                    if let Some(old) = self.splines.get(spline) {
                        let reach = self.spline_change(&old.value, &parsed);
                        union_tiles(&mut touched, Some(reach));
                    }
                    self.splines.insert(
                        spline.clone(),
                        Source {
                            text,
                            value: parsed,
                        },
                    );
                }
                StackSource::Rules { rules } => {
                    let text = read(&dir.join(rules))?;
                    if self.rules.get(rules).is_some_and(|s| s.text == text) {
                        continue;
                    }
                    let parsed = Rules::parse(&text).map_err(|e| format!("`{rules}`: {e}"))?;
                    if self.rules.contains_key(rules) {
                        touched = None;
                    }
                    self.rules.insert(
                        rules.clone(),
                        Source {
                            text,
                            value: parsed,
                        },
                    );
                }
                StackSource::Water { body, .. } => {
                    let text = read(&dir.join(body))?;
                    if self.waters.get(body).is_some_and(|s| s.text == text) {
                        continue;
                    }
                    let parsed = ackee_water::WaterBody::parse(&text)
                        .map_err(|e| format!("`{body}`: {e}"))?;
                    if self.waters.contains_key(body) {
                        touched = None;
                    }
                    self.waters.insert(
                        body.clone(),
                        Source {
                            text,
                            value: parsed,
                        },
                    );
                }
                StackSource::Scatter { scatter } => {
                    // The scatter and the splines its samplers follow, as one text, so a
                    // moved avenue counts as a changed scatter.
                    let path = dir.join(scatter);
                    let parsed = crate::scatter::Scatter::load(&path)?;
                    let mut text = read(&path)?;
                    for spline in parsed.splines.values() {
                        text.push('\n');
                        text.push_str(&spline.to_ron());
                    }
                    if self.scatters.get(scatter).is_some_and(|s| s.text == text) {
                        continue;
                    }
                    if self.scatters.contains_key(scatter) {
                        touched = None;
                    }
                    self.scatters.insert(
                        scatter.clone(),
                        Source {
                            text,
                            value: parsed,
                        },
                    );
                }
            }
        }
        // A rule's flow condition reads a generator's flow output from below it.
        for (index, layer) in stack.iter().enumerate() {
            if let StackSource::Rules { rules } = &layer.source
                && self.rules[rules]
                    .value
                    .rules
                    .iter()
                    .any(|r| r.flow.is_some())
                && !stack[..index].iter().any(|below| match &below.source {
                    StackSource::Generator { graph } => {
                        self.graphs[graph].value.outputs.flow.is_some()
                    }
                    _ => false,
                })
            {
                return Err(format!(
                    "`{rules}` has a flow condition, but no generator below it has a flow output"
                ));
            }
        }
        Ok(touched)
    }

    /// Replaces a spline (as the editor does while a control point is dragged).
    pub fn set_spline(&mut self, name: &str, spline: Spline) {
        let text = spline.to_ron();
        self.splines.insert(
            name.to_owned(),
            Source {
                text,
                value: spline,
            },
        );
    }

    /// Replaces a rule set.
    pub fn set_rules(&mut self, name: &str, rules: Rules) {
        let text = rules.to_ron();
        self.rules
            .insert(name.to_owned(), Source { text, value: rules });
    }

    pub fn spline(&self, name: &str) -> Option<&Spline> {
        self.splines.get(name).map(|s| &s.value)
    }

    pub fn graph(&self, name: &str) -> Option<&Graph> {
        self.graphs.get(name).map(|s| &s.value)
    }

    pub fn scatter(&self, name: &str) -> Option<&crate::scatter::Scatter> {
        self.scatters.get(name).map(|s| &s.value)
    }

    /// The manifest the stack belongs to.
    pub fn manifest(&self) -> &Path {
        &self.manifest
    }

    /// A graph of the stack, its water routed over the whole terrain (once, then kept until
    /// its file changes).
    pub fn prepared(&mut self, name: &str) -> Result<Arc<Prepared>, String> {
        if let Some(prepared) = self.prepared.get(name) {
            return Ok(prepared.clone());
        }
        let graph = &self
            .graphs
            .get(name)
            .ok_or_else(|| format!("`{name}` is not a graph of the stack"))?
            .value;
        let prepared = Arc::new(graph.prepare_with(self.images.clone(), crate::Mode::Auto)?);
        self.prepared.insert(name.to_owned(), prepared.clone());
        Ok(prepared)
    }

    /// Prepares every visible generator of `stack` on the GPU (Phase 57f,
    /// [`Graph::prepare_gpu`]): the next [`Self::rebuild`] cuts its tiles from the GPU's
    /// whole-terrain fields. [`Self::forget_prepared`] goes back to the CPU's.
    pub fn prepare_gpu(
        &mut self,
        stack: &[StackLayer],
        jobs: &mut ackee_gpu_jobs::GpuJobs,
    ) -> Result<(), String> {
        for layer in stack.iter().filter(|l| l.visible && l.opacity > 0.0) {
            if let StackSource::Generator { graph } = &layer.source {
                let source = self
                    .graphs
                    .get(graph)
                    .ok_or_else(|| format!("no generator graph `{graph}`"))?;
                let prepared = source.value.prepare_gpu(self.images.clone(), jobs)?;
                self.prepared.insert(graph.clone(), Arc::new(prepared));
            }
        }
        Ok(())
    }

    /// Drops every prepared generator, so the next rebuild prepares them again on the CPU.
    pub fn forget_prepared(&mut self) {
        self.prepared.clear();
    }

    /// [`Self::rebuild`] on the device asked for (Phase 57f): with `Gpu` (or `verify`) its
    /// generators are evaluated over the whole terrain on the GPU, and with `verify` the tiles
    /// are rebuilt on the CPU too and every height held to the CPU's within
    /// `gpu::TOLERANCE` of the height range (and a sample's rounding). `auto` keeps the CPU,
    /// whose tiles are the ones the manifest's hashes are of.
    pub fn rebuild_on(
        &mut self,
        asset: &mut TerrainAsset,
        only: Option<&[(u32, u32)]>,
        device: ackee_gpu_jobs::ToolDevice,
        verify: bool,
    ) -> Result<(Vec<(u32, u32)>, ackee_gpu_jobs::Ran), String> {
        use ackee_gpu_jobs::{GpuJobs, Ran, ToolDevice};
        if device != ToolDevice::Gpu && !verify {
            return Ok((self.rebuild(asset, only)?, Ran::Cpu { reason: None }));
        }
        let stack = asset.manifest.stack.clone();
        let reference = match verify {
            true => {
                self.forget_prepared();
                let mut cpu = asset.clone();
                self.rebuild(&mut cpu, only)?;
                Some(cpu)
            }
            false => None,
        };
        let prepared = GpuJobs::shared().and_then(|shared| {
            let mut jobs = shared.lock().unwrap_or_else(|p| p.into_inner());
            self.prepare_gpu(&stack, &mut jobs)
        });
        if let Err(reason) = prepared {
            self.forget_prepared();
            if verify {
                return Err(format!(
                    "terrain: --verify compared nothing: the GPU path did not run ({reason})"
                ));
            }
            ackee_core::log::warn!(%reason, "building the terrain on the CPU instead");
            return Ok((
                self.rebuild(asset, only)?,
                Ran::Cpu {
                    reason: Some(reason),
                },
            ));
        }
        let changed = self.rebuild(asset, only);
        self.forget_prepared();
        let changed = changed?;
        if let Some(reference) = reference {
            let worst = tile_height_difference(asset, &reference);
            let allowed = (crate::gpu::TOLERANCE * f64::from(u16::MAX)).ceil() as u32 + 1;
            if worst > allowed {
                return Err(format!(
                    "terrain: the GPU's heights are up to {worst} samples from the CPU's, past \
                     {allowed}; the GPU path is broken on this machine"
                ));
            }
        }
        Ok((changed, Ran::Gpu))
    }

    fn prepare_all(&mut self, stack: &[StackLayer]) -> Result<(), String> {
        for layer in stack.iter().filter(|l| l.visible && l.opacity > 0.0) {
            if let StackSource::Generator { graph } = &layer.source {
                self.prepared(graph)?;
            }
        }
        Ok(())
    }

    fn tile_metres(&self) -> f32 {
        self.frame.spacing * CELL_RESOLUTION as f32
    }

    /// The tiles a change of a spline reaches: where the control points that moved shape the
    /// curve, before and after; or the whole curve, before and after, for any other change.
    fn spline_change(&self, old: &Spline, new: &Spline) -> BTreeSet<(u32, u32)> {
        let same_but_points = old.points.len() == new.points.len()
            && Spline {
                points: new.points.clone(),
                ..old.clone()
            } == *new;
        if !same_but_points {
            let mut out = self.spline_tiles(old);
            out.extend(self.spline_tiles(new));
            return out;
        }
        let mut out = BTreeSet::new();
        for i in (0..old.points.len()).filter(|&i| old.points[i] != new.points[i]) {
            for spline in [old, new] {
                out.extend(Spline::tiles_in(
                    spline.bounds(Some(i)),
                    self.tile_metres(),
                    self.tiles,
                ));
            }
        }
        out
    }

    fn spline_tiles(&self, spline: &Spline) -> BTreeSet<(u32, u32)> {
        Spline::tiles_in(spline.bounds(None), self.tile_metres(), self.tiles)
            .into_iter()
            .collect()
    }

    /// The tiles a layer's heights or paint reach (`None`: every tile).
    pub fn layer_tiles(&self, layer: &StackLayer) -> Tiles {
        match &layer.source {
            StackSource::Paint { tiles } => Some(tiles.iter().map(|t| t.tile).collect()),
            StackSource::Spline { spline } => {
                Some(self.spline_tiles(&self.splines.get(spline)?.value))
            }
            StackSource::Water { body, offset } => {
                let water = &self.waters.get(body)?.value;
                let (min, max) = water.bounds()?;
                let reach = water.shore;
                Some(
                    Spline::tiles_in(
                        [
                            min[0] + offset[0] - reach,
                            min[1] + offset[2] - reach,
                            max[0] + offset[0] + reach,
                            max[1] + offset[2] + reach,
                        ],
                        self.tile_metres(),
                        self.tiles,
                    )
                    .into_iter()
                    .collect(),
                )
            }
            StackSource::Generator { .. }
            | StackSource::Rules { .. }
            | StackSource::Scatter { .. } => None,
        }
    }

    /// The tiles that can change when the stack goes from `old` to `new`, its files as they are
    /// now: where each layer that was added, removed, moved or changed acts, grown by a tile
    /// where rules or a scatter read the ground beside a sample.
    pub fn changed_tiles(&self, old: &[StackLayer], new: &[StackLayer]) -> Tiles {
        let mut touched: Tiles = Some(BTreeSet::new());
        // Layers that are the same in both, matched in order; the rest were added or removed.
        let mut used = vec![false; old.len()];
        let mut matched: Vec<(usize, usize)> = Vec::new();
        let mut unmatched_new = Vec::new();
        for (j, layer) in new.iter().enumerate() {
            match (0..old.len()).find(|&i| !used[i] && old[i] == *layer) {
                Some(i) => {
                    used[i] = true;
                    matched.push((i, j));
                }
                None => unmatched_new.push(j),
            }
        }
        // A matched layer whose order among the matched ones changed has moved.
        let keep = longest_increasing(&matched.iter().map(|m| m.0).collect::<Vec<_>>());
        for (k, &(i, _)) in matched.iter().enumerate() {
            if !keep.contains(&k) {
                union_tiles(&mut touched, self.layer_tiles(&old[i]));
            }
        }
        let mut unmatched_old: Vec<usize> = (0..old.len()).filter(|&i| !used[i]).collect();
        for j in unmatched_new {
            let layer = &new[j];
            // A paint layer that only gained or lost tiles changed only those.
            let same_paint = unmatched_old.iter().position(|&i| {
                let o = &old[i];
                o.name == layer.name
                    && o.visible == layer.visible
                    && o.opacity == layer.opacity
                    && o.blend == layer.blend
                    && matches!(
                        (&o.source, &layer.source),
                        (StackSource::Paint { .. }, StackSource::Paint { .. })
                    )
            });
            match same_paint {
                Some(at) => {
                    let i = unmatched_old.remove(at);
                    let (StackSource::Paint { tiles: a }, StackSource::Paint { tiles: b }) =
                        (&old[i].source, &layer.source)
                    else {
                        unreachable!("both paint");
                    };
                    let mut differ = BTreeSet::new();
                    for t in a.iter().filter(|t| !b.contains(t)) {
                        differ.insert(t.tile);
                    }
                    for t in b.iter().filter(|t| !a.contains(t)) {
                        differ.insert(t.tile);
                    }
                    union_tiles(&mut touched, Some(differ));
                }
                None => union_tiles(&mut touched, self.layer_tiles(layer)),
            }
        }
        for i in unmatched_old {
            union_tiles(&mut touched, self.layer_tiles(&old[i]));
        }
        let reads_beside = |stack: &[StackLayer]| {
            stack.iter().any(|l| {
                l.visible
                    && matches!(
                        l.source,
                        StackSource::Rules { .. } | StackSource::Scatter { .. }
                    )
            })
        };
        if let Some(set) = &mut touched
            && !set.is_empty()
            && (reads_beside(old) || reads_beside(new))
        {
            let grown: BTreeSet<(u32, u32)> = set
                .iter()
                .flat_map(|&(x, z)| {
                    let (x, z) = (i64::from(x), i64::from(z));
                    (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| (x + dx, z + dz)))
                })
                .filter(|&(x, z)| {
                    x >= 0 && z >= 0 && x < i64::from(self.tiles.0) && z < i64::from(self.tiles.1)
                })
                .map(|(x, z)| (x as u32, z as u32))
                .collect();
            *set = grown;
        }
        touched
    }

    /// The margin a tile is evaluated with for this stack: a sample either side where rules
    /// read the slope.
    fn margin(stack: &[StackLayer]) -> usize {
        usize::from(
            stack
                .iter()
                .any(|l| l.visible && matches!(l.source, StackSource::Rules { .. })),
        )
    }

    fn delta(&self, hash: &str) -> Result<Arc<Delta>, String> {
        if let Some(delta) = self.deltas.lock().expect("not poisoned").get(hash) {
            return Ok(delta.clone());
        }
        let delta = Arc::new(load_delta(&self.manifest, hash)?);
        self.deltas
            .lock()
            .expect("not poisoned")
            .insert(hash.to_owned(), delta.clone());
        Ok(delta)
    }

    /// One tile of the stack. Its generators must have been prepared ([`Self::prepared`];
    /// [`Self::rebuild`] does it).
    pub fn evaluate_tile(&self, stack: &[StackLayer], x: u32, z: u32) -> Result<Working, String> {
        let tile = Rect::tile(x, z);
        let rect = tile
            .grow(Self::margin(stack))
            .intersect(Rect::terrain(self.tiles));
        Ok(self.evaluate_region(stack, rect)?.window(tile))
    }

    /// The stack over any region of the terrain's samples.
    pub fn evaluate_region(&self, stack: &[StackLayer], rect: Rect) -> Result<Working, String> {
        let mut tile = Working::new(rect);
        for layer in stack.iter().filter(|l| l.visible && l.opacity > 0.0) {
            let opacity = layer.opacity.clamp(0.0, 1.0);
            match &layer.source {
                StackSource::Paint { .. } => {
                    // Each sample from the delta of the tile that owns it.
                    let mut heights = Field::over(rect, f32::NAN);
                    let mut splat: Vec<(u8, Field)> = Vec::new();
                    let mut painted = false;
                    for z in rect.z..rect.end_z() {
                        let (tz, row) = owner(z, self.tiles.1);
                        let mut x = rect.x;
                        while x < rect.end_x() {
                            let (tx, column) = owner(x, self.tiles.0);
                            // The run of this row the same tile owns.
                            let run_end = (i64::from((tx + 1) * CELL_RESOLUTION) + 1)
                                .min(rect.end_x())
                                .max(x + 1);
                            if let Some(hash) = layer.painted((tx, tz)) {
                                painted = true;
                                let delta = self.delta(hash)?;
                                for (k, gx) in (x..run_end).enumerate() {
                                    let i = Delta::index(column + k as u32, row);
                                    let at = ((z - rect.z) as usize, (gx - rect.x) as usize);
                                    heights.set(at.1, at.0, delta.heights[i]);
                                    for (layer, weights) in &delta.splat {
                                        let field = match splat.iter_mut().find(|s| s.0 == *layer) {
                                            Some(s) => &mut s.1,
                                            None => {
                                                splat.push((*layer, Field::over(rect, f32::NAN)));
                                                &mut splat.last_mut().expect("pushed").1
                                            }
                                        };
                                        field.set(at.1, at.0, weights[i]);
                                    }
                                }
                            }
                            x = run_end;
                        }
                    }
                    if !painted {
                        continue;
                    }
                    splat.sort_by_key(|s| s.0);
                    let values = heights.map(|h| if h.is_nan() { 0.0 } else { h });
                    tile.blend(layer.blend, &values, |i| {
                        if heights.data[i].is_nan() {
                            0.0
                        } else {
                            opacity
                        }
                    });
                    for (splat, weights) in &splat {
                        tile.paint(usize::from(*splat), |i| {
                            let w = weights.data[i];
                            if w.is_nan() { 0.0 } else { w * opacity }
                        });
                    }
                }
                StackSource::Generator { graph } => {
                    let prepared = self
                        .prepared
                        .get(graph)
                        .ok_or_else(|| format!("`{graph}` has not been prepared"))?;
                    let fields = prepared.region(rect)?;
                    tile.blend(layer.blend, &fields.height, |_| opacity);
                    for (splat, mask) in &fields.splat {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                    if let Some(density) = fields.density {
                        tile.density = Some(density);
                    }
                    if let Some(biome) = fields.biome {
                        tile.biome = Some(biome);
                    }
                    if let Some(flow) = fields.flow {
                        tile.flow = Some(flow);
                    }
                }
                StackSource::Spline { spline } => {
                    let fields = self.splines[spline]
                        .value
                        .rasterize(&tile.height, self.frame);
                    tile.blend(layer.blend, &fields.height, |i| {
                        fields.weight.data[i] * opacity
                    });
                    if let Some((splat, mask)) = &fields.paint {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                }
                StackSource::Rules { rules } => {
                    let ground = Ground {
                        height: &tile.height,
                        spacing: self.frame.spacing,
                        height_range: self.frame.height_range,
                        biome: tile.biome.as_ref(),
                        flow: tile.flow.as_ref(),
                    };
                    let masks = self.rules[rules].value.masks(&ground);
                    for (splat, mask) in &masks {
                        tile.paint(*splat, |i| mask.data[i] * opacity);
                    }
                }
                // Applied to the whole terrain once its tiles are built.
                StackSource::Scatter { .. } => {}
                StackSource::Water { body, offset } => {
                    let water = &self.waters[body].value;
                    let s = self.frame.spacing;
                    let range = self.frame.height_range;
                    let mut bed = tile.height.same_shape(0.0);
                    let mut weight = tile.height.same_shape(0.0);
                    for row in 0..rect.height {
                        for column in 0..rect.width {
                            let gx = (rect.x + column as i64) as f32 * s - offset[0];
                            let gz = (rect.z + row as i64) as f32 * s - offset[2];
                            if let Some((y, w)) = water.carve(gx, gz) {
                                bed.set(column, row, (y + offset[1]) / range);
                                weight.set(column, row, w);
                            }
                        }
                    }
                    tile.blend(layer.blend, &bed, |i| weight.data[i] * opacity);
                }
            }
        }
        Ok(tile)
    }

    /// Rebuilds the tiles named (every tile for `None`) from the stack, then rehashes the
    /// terrain, updates the biome map where a generator gives one, and scatters the stack's
    /// scatter layers over the rebuilt tiles. Returns the tiles whose content changed.
    pub fn rebuild(
        &mut self,
        asset: &mut TerrainAsset,
        only: Option<&[(u32, u32)]>,
    ) -> Result<Vec<(u32, u32)>, String> {
        let stack = asset.manifest.stack.clone();
        self.prepare_all(&stack)?;
        let coords: Vec<(u32, u32)> = match only {
            Some(list) => list.to_vec(),
            None => asset.manifest.tile_coords().collect(),
        };
        let built: Vec<((u32, u32), Working)> = {
            let this = &*self;
            ackee_core::tasks::install(|| {
                coords
                    .par_iter()
                    .map(|&(x, z)| this.evaluate_tile(&stack, x, z).map(|t| ((x, z), t)))
                    .collect::<Result<_, String>>()
            })?
        };
        let before: Vec<TileData> = asset
            .manifest
            .tile_coords()
            .map(|(x, z)| asset.tile(x, z).clone())
            .collect();
        let mut biomes = HashMap::new();
        for ((x, z), mut working) in built {
            if let Some(biome) = working.biome.take() {
                biomes.insert((x, z), biome);
            }
            let tile = working.into_tile(asset.tile(x, z));
            *asset.tile_mut(x, z) = tile;
        }
        if !biomes.is_empty() {
            let tiles = asset.manifest.tiles;
            let map = self
                .biome
                .get_or_insert_with(|| BiomeMap::new(tiles, crate::scatter::BIOME_STEP));
            let step = map.step;
            for z in 0..map.depth {
                for x in 0..map.width {
                    let (gx, gz) = (x * step, z * step);
                    let tx = (gx / CELL_RESOLUTION).min(tiles.0 - 1);
                    let tz = (gz / CELL_RESOLUTION).min(tiles.1 - 1);
                    if let Some(field) = biomes.get(&(tx, tz)) {
                        let v = field.get(
                            (gx - tx * CELL_RESOLUTION) as usize,
                            (gz - tz * CELL_RESOLUTION) as usize,
                        );
                        map.set(x, z, v.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
        }
        let tile_metres = self.tile_metres();
        for layer in stack.iter().filter(|l| l.visible) {
            if let StackSource::Scatter { scatter } = &layer.source {
                for &(x, z) in &coords {
                    let area = [
                        x as f32 * tile_metres,
                        z as f32 * tile_metres,
                        (x + 1) as f32 * tile_metres,
                        (z + 1) as f32 * tile_metres,
                    ];
                    crate::apply::apply_scatter(
                        &self.scatters[scatter].value,
                        asset,
                        self.frame,
                        self.biome.as_ref(),
                        &[],
                        Some(area),
                    )?;
                }
            }
        }
        asset.update_hashes();
        Ok(asset
            .manifest
            .tile_coords()
            .zip(before)
            .filter(|((x, z), old)| asset.tile(*x, *z) != old)
            .map(|(coords, _)| coords)
            .collect())
    }

    /// The props the stack's scatter layers place over the whole terrain (for the editor and
    /// the cook to put in the scene).
    pub fn props(&self, asset: &TerrainAsset) -> Result<Vec<crate::apply::Prop>, String> {
        let mut out = Vec::new();
        for layer in asset.manifest.stack.iter().filter(|l| l.visible) {
            if let StackSource::Scatter { scatter } = &layer.source {
                let mut copy = asset.clone();
                let placed = crate::apply::apply_scatter(
                    &self.scatters[scatter].value,
                    &mut copy,
                    self.frame,
                    self.biome.as_ref(),
                    &[],
                    None,
                )?;
                out.extend(placed.props);
            }
        }
        Ok(out)
    }

    /// Folds a sculpted or painted change into paint layer `index` of `stack`: `before` and
    /// `after` are the tile either side of a stroke. Where the heights changed, the layer takes
    /// the value that, blended over the layers below it at its opacity, gives the stroke's
    /// height exactly; where the paint changed, it takes the weights that give the stroke's
    /// splat exactly. Rebuilding the stack then gives back what the stroke left, sample for
    /// sample, unless a layer above the selected one changes the same samples (or the layer's
    /// blend cannot reach the height: a `Max` layer cannot lower ground). Writes the new delta
    /// and points the layer at it.
    pub fn record_stroke(
        &mut self,
        stack: &mut [StackLayer],
        index: usize,
        tile: (u32, u32),
        before: &TileData,
        after: &TileData,
    ) -> Result<(), String> {
        let layer = stack
            .get(index)
            .ok_or_else(|| format!("the stack has no layer {index}"))?
            .clone();
        if !matches!(layer.source, StackSource::Paint { .. }) {
            return Err(format!("`{}` is not a paint layer", layer.name));
        }
        self.prepare_all(&stack[..index])?;
        let below = self.evaluate_tile(&stack[..index], tile.0, tile.1)?;
        let mut delta = match layer.painted(tile) {
            Some(hash) => (*self.delta(hash)?).clone(),
            None => Delta::default(),
        };
        let opacity = layer.opacity.clamp(0.0, 1.0).max(1e-3);
        let mut changed = false;
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let i = Delta::index(column, row);
                let (b, a) = (before.height(column, row), after.height(column, row));
                if a != b {
                    changed = true;
                    delta.heights[i] = exact_height(layer.blend, below.height.data[i], a, opacity);
                }
                let (bw, aw) = (before.splat(column, row), after.splat(column, row));
                if aw != bw {
                    changed = true;
                    // Every layer's share in order, the first over everything below, so the
                    // paint gives `aw` whatever is under it.
                    let mut sum = 0u32;
                    for (l, &weight) in aw.iter().enumerate() {
                        sum += u32::from(weight);
                        let alpha = if l == 0 {
                            1.0
                        } else if sum > 0 {
                            f32::from(weight) / sum as f32
                        } else {
                            0.0
                        };
                        let value = (alpha / opacity).min(1.0);
                        if value > 0.0 || delta.splat.iter().any(|(s, _)| usize::from(*s) == l) {
                            delta.splat_mut(l as u8)[i] = value;
                        }
                    }
                }
            }
        }
        if changed {
            let hash = save_delta(&self.manifest, &delta)
                .map_err(|e| format!("cannot write a layer: {e}"))?;
            let empty = delta.is_empty();
            self.deltas
                .lock()
                .expect("not poisoned")
                .insert(hash.clone(), Arc::new(delta));
            stack[index].set_painted(tile, (!empty).then_some(hash));
        }
        Ok(())
    }
}

/// The value a layer must hold for `blend` over `below` at `opacity` to give `target` once
/// quantized, as near as the blend allows.
fn exact_height(blend: StackBlend, below: f32, target: u16, opacity: f32) -> f32 {
    let t = f32::from(target) / 65535.0;
    let mut value = match blend {
        StackBlend::Add => (t - below) / opacity,
        StackBlend::Subtract => (below - t) / opacity,
        StackBlend::Alpha | StackBlend::Max | StackBlend::Min => below + (t - below) / opacity,
    };
    // Rounding can leave the blend a step off: walk the value a float at a time until the
    // quantized result is the target.
    let rising = blend != StackBlend::Subtract;
    for _ in 0..256 {
        let got = crate::quantize(blend.apply(below, value, opacity));
        if got == target {
            break;
        }
        value = if (got < target) == rising {
            value.next_up()
        } else {
            value.next_down()
        };
    }
    value
}

/// The indices (into `values`) of a longest strictly increasing run, as a set.
fn longest_increasing(values: &[usize]) -> BTreeSet<usize> {
    let n = values.len();
    let mut length = vec![1usize; n];
    let mut previous = vec![usize::MAX; n];
    for i in 0..n {
        for j in 0..i {
            if values[j] < values[i] && length[j] + 1 > length[i] {
                length[i] = length[j] + 1;
                previous[i] = j;
            }
        }
    }
    let mut out = BTreeSet::new();
    if let Some(mut at) = (0..n).max_by_key(|&i| (length[i], std::cmp::Reverse(i))) {
        loop {
            out.insert(at);
            if previous[at] == usize::MAX {
                break;
            }
            at = previous[at];
        }
    }
    out
}

/// A stack of one paint layer holding the terrain as its tiles are now: how a terrain without
/// a stack becomes one, and what collapsing a stack leaves.
pub fn base_layer(manifest: &Path, asset: &TerrainAsset, name: &str) -> Result<StackLayer, String> {
    let mut layer = StackLayer::paint(name, StackBlend::Alpha);
    for (x, z) in asset.manifest.tile_coords() {
        let tile = asset.tile(x, z);
        let mut delta = Delta::default();
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let i = Delta::index(column, row);
                delta.heights[i] = f32::from(tile.height(column, row)) / 65535.0;
                // Every layer's share in order, the first over everything below (as a stroke
                // records paint), so the bytes come back exactly.
                let weights = tile.splat(column, row);
                let mut sum = 0u32;
                for (l, &weight) in weights.iter().enumerate() {
                    sum += u32::from(weight);
                    let alpha = if l == 0 {
                        1.0
                    } else if sum > 0 {
                        f32::from(weight) / sum as f32
                    } else {
                        0.0
                    };
                    if alpha > 0.0 {
                        delta.splat_mut(l as u8)[i] = alpha;
                    }
                }
            }
        }
        let hash =
            save_delta(manifest, &delta).map_err(|e| format!("cannot write a layer: {e}"))?;
        layer.set_painted((x, z), Some(hash));
    }
    Ok(layer)
}

/// Flattens the stack into one base layer holding what it evaluates to, as Unreal's
/// "collapse" does.
pub fn collapse(manifest: &Path, asset: &mut TerrainAsset) -> Result<(), String> {
    let layer = base_layer(manifest, asset, "Base")?;
    asset.manifest.stack = vec![layer];
    Ok(())
}

/// The largest difference between two terrains' heights, in height samples, over every tile.
pub fn tile_height_difference(a: &TerrainAsset, b: &TerrainAsset) -> u32 {
    let mut worst = 0u32;
    for (x, z) in a.manifest.tile_coords() {
        let (ta, tb) = (a.tile(x, z), b.tile(x, z));
        for row in 0..=CELL_RESOLUTION {
            for column in 0..=CELL_RESOLUTION {
                let d = u32::from(ta.height(column, row).abs_diff(tb.height(column, row)));
                worst = worst.max(d);
            }
        }
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_edge_belongs_to_the_lower_tile() {
        assert_eq!(owner(0, 4), (0, 0));
        assert_eq!(owner(255, 4), (0, 255));
        assert_eq!(owner(256, 4), (0, 256));
        assert_eq!(owner(257, 4), (1, 1));
        assert_eq!(owner(1024, 4), (3, 256));
    }

    #[test]
    fn weights_quantize_to_255_rounding_to_nearest() {
        let mut w = [0.0f32; MAX_LAYERS];
        w[0] = 100.0 / 255.0 - 1e-6;
        w[3] = 155.0 / 255.0 + 1e-6;
        let q = quantize_weights(&w);
        assert_eq!((q[0], q[3]), (100, 155));
        assert_eq!(q.iter().map(|&v| u32::from(v)).sum::<u32>(), 255);
    }

    #[test]
    fn a_strokes_height_is_found_exactly_for_every_blend() {
        for blend in StackBlend::ALL {
            for (below, target, opacity) in [
                (0.3f32, 20000u16, 1.0f32),
                (0.31234, 21011, 0.37),
                (0.0, 65535, 0.5),
                (0.7, 47000, 0.81),
            ] {
                let reachable = match blend {
                    StackBlend::Max => f32::from(target) / 65535.0 >= below,
                    StackBlend::Min => f32::from(target) / 65535.0 <= below,
                    _ => true,
                };
                if !reachable {
                    continue;
                }
                let v = exact_height(blend, below, target, opacity);
                assert_eq!(
                    crate::quantize(blend.apply(below, v, opacity)),
                    target,
                    "{blend:?} over {below} at {opacity}"
                );
            }
        }
    }

    #[test]
    fn moved_layers_are_found() {
        assert_eq!(
            longest_increasing(&[0, 1, 2, 3]),
            BTreeSet::from([0, 1, 2, 3])
        );
        // Layer 3 moved to the bottom: only it is out of order.
        assert_eq!(longest_increasing(&[3, 0, 1, 2]), BTreeSet::from([1, 2, 3]));
    }
}

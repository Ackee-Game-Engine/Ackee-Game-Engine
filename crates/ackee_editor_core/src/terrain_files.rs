//! The files a terrain's layer stack names, open for editing (Phase 51h): generator graphs,
//! scatters, rules and splines, each with its own undo history, the generator's preview, and
//! the brush drawn on the ground as a decal.
//!
//! A file is edited in memory ([`TerrainFile::edit`], one undo step an edit, refused when the
//! result does not check) and written when it is applied ([`Editor::apply_terrain_files`]):
//! the stack's context reads it again and rebuilds what it reaches, as one undo step of the
//! scene with the tiles it changed. Undoing a file's edits is the file's own history, as a
//! graph tab's is.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::terragen::graph::{Graph, Images, Node, Op};
use ackee_engine::terragen::rules::Rules;
use ackee_engine::terragen::scatter::Scatter;
use ackee_engine::terragen::spline::Spline;

use crate::editor::Editor;

/// A file of a terrain's stack, as text.
pub trait TerrainText: Clone + PartialEq + Sized {
    fn parse_text(text: &str) -> Result<Self, String>;
    fn to_text(&self) -> String;
}

impl TerrainText for Graph {
    fn parse_text(text: &str) -> Result<Self, String> {
        Graph::parse(text)
    }
    fn to_text(&self) -> String {
        self.to_ron()
    }
}

impl TerrainText for Scatter {
    fn parse_text(text: &str) -> Result<Self, String> {
        Scatter::parse(text)
    }
    fn to_text(&self) -> String {
        self.to_ron()
    }
}

impl TerrainText for Rules {
    fn parse_text(text: &str) -> Result<Self, String> {
        Rules::parse(text)
    }
    fn to_text(&self) -> String {
        self.to_ron()
    }
}

impl TerrainText for Spline {
    fn parse_text(text: &str) -> Result<Self, String> {
        Spline::parse(text)
    }
    fn to_text(&self) -> String {
        self.to_ron()
    }
}

/// One file of a stack, open: what it holds now, what it held when last written, and its
/// history.
#[derive(Debug, Clone)]
pub struct TerrainFile<T> {
    path: PathBuf,
    value: T,
    saved: T,
    undo: Vec<T>,
    redo: Vec<T>,
}

impl<T: TerrainText> TerrainFile<T> {
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let value = T::parse_text(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        Ok(Self {
            path: path.to_owned(),
            saved: value.clone(),
            value,
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn value(&self) -> &T {
        &self.value
    }

    /// Whether it differs from the file.
    pub fn dirty(&self) -> bool {
        self.value != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Changes it: one undo step, kept only if `change` succeeds and the result reads back
    /// (a graph's wiring checks). Returns whether anything changed.
    pub fn edit(
        &mut self,
        change: impl FnOnce(&mut T) -> Result<(), String>,
    ) -> Result<bool, String> {
        let mut next = self.value.clone();
        change(&mut next)?;
        // What a file would hold must read back: a graph must check.
        T::parse_text(&next.to_text())?;
        if next == self.value {
            return Ok(false);
        }
        self.undo.push(std::mem::replace(&mut self.value, next));
        self.redo.clear();
        Ok(true)
    }

    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(previous) => {
                self.redo.push(std::mem::replace(&mut self.value, previous));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(&mut self.value, next));
                true
            }
            None => false,
        }
    }

    /// Writes it, if it changed. Returns whether it was written.
    pub fn save(&mut self) -> Result<bool, String> {
        if !self.dirty() {
            return Ok(false);
        }
        std::fs::write(&self.path, self.value.to_text())
            .map_err(|e| format!("cannot write `{}`: {e}", self.path.display()))?;
        self.saved = self.value.clone();
        Ok(true)
    }
}

/// An open stack file of any kind.
#[derive(Debug, Clone)]
pub enum OpenTerrainFile {
    Graph(TerrainFile<Graph>),
    Scatter(TerrainFile<Scatter>),
    Rules(TerrainFile<Rules>),
    Spline(TerrainFile<Spline>),
}

impl OpenTerrainFile {
    fn save(&mut self) -> Result<bool, String> {
        match self {
            Self::Graph(f) => f.save(),
            Self::Scatter(f) => f.save(),
            Self::Rules(f) => f.save(),
            Self::Spline(f) => f.save(),
        }
    }
}

// ----- Generator graphs ----------------------------------------------------------------------

/// The node kinds a generator graph has, for a tool's menu: a name and a node of that kind
/// with its defaults (reading `input` where it reads one).
pub fn node_kinds() -> &'static [&'static str] {
    &[
        "Fbm",
        "Ridged",
        "Billow",
        "Worley",
        "DomainWarp",
        "Constant",
        "Ramp",
        "IslandFalloff",
        "Mountain",
        "Crater",
        "Plateau",
        "Add",
        "Subtract",
        "Multiply",
        "Max",
        "Min",
        "Lerp",
        "Mask",
        "Scale",
        "Terrace",
        "Curve",
        "Blur",
        "Clamp",
        "Level",
        "HydraulicErosion",
        "ThermalErosion",
        "DropletErosion",
        "Wear",
        "Deposition",
        "FlowAccumulation",
        "RiverCarve",
        "Slope",
        "Height",
        "Curvature",
    ]
}

/// A node of `kind` with its defaults, reading `input` (and `other`, for a node of two) where
/// it reads anything.
pub fn default_op(kind: &str, input: &str, other: &str) -> Option<Op> {
    let i = || input.to_owned();
    let o = || other.to_owned();
    Some(match kind {
        "Fbm" => Op::Fbm {
            frequency: 4.0,
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
        },
        "Ridged" => Op::Ridged {
            frequency: 4.0,
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
        },
        "Billow" => Op::Billow {
            frequency: 4.0,
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
        },
        "Worley" => Op::Worley {
            frequency: 8.0,
            jitter: 1.0,
        },
        "DomainWarp" => Op::DomainWarp {
            input: i(),
            frequency: 3.0,
            strength: 0.01,
            curl: false,
        },
        "Constant" => Op::Constant(0.5),
        "Ramp" => Op::Ramp {
            from: (0.0, 0.5),
            to: (1.0, 0.5),
        },
        "IslandFalloff" => Op::IslandFalloff {
            radius: 0.3,
            power: 2.0,
        },
        "Mountain" => Op::Mountain {
            center: (0.5, 0.5),
            radius: 0.2,
            height: 0.5,
        },
        "Crater" => Op::Crater {
            center: (0.5, 0.5),
            radius: 0.1,
            depth: 0.1,
            rim: 0.02,
        },
        "Plateau" => Op::Plateau {
            input: i(),
            height: 0.6,
            sharpness: 2.0,
        },
        "Add" => Op::Add { a: i(), b: o() },
        "Subtract" => Op::Subtract { a: i(), b: o() },
        "Multiply" => Op::Multiply { a: i(), b: o() },
        "Max" => Op::Max { a: i(), b: o() },
        "Min" => Op::Min { a: i(), b: o() },
        "Lerp" => Op::Lerp {
            a: i(),
            b: o(),
            t: o(),
        },
        "Mask" => Op::Mask {
            input: i(),
            mask: o(),
            otherwise: i(),
        },
        "Scale" => Op::Scale {
            input: i(),
            scale: 1.0,
            offset: 0.0,
        },
        "Terrace" => Op::Terrace {
            input: i(),
            steps: 8,
            sharpness: 0.5,
        },
        "Curve" => Op::Curve {
            input: i(),
            points: vec![(0.0, 0.0), (1.0, 1.0)],
        },
        "Blur" => Op::Blur {
            input: i(),
            radius: 2,
        },
        "Clamp" => Op::Clamp {
            input: i(),
            min: 0.0,
            max: 1.0,
        },
        "Level" => Op::Level {
            input: i(),
            in_min: 0.0,
            in_max: 1.0,
            out_min: 0.0,
            out_max: 1.0,
        },
        "HydraulicErosion" => Op::HydraulicErosion {
            input: i(),
            settings: Default::default(),
        },
        "ThermalErosion" => Op::ThermalErosion {
            input: i(),
            iterations: 10,
            angle: 35.0,
        },
        "DropletErosion" => Op::DropletErosion {
            input: i(),
            droplets: 400,
            lifetime: 48,
            rounds: 2,
        },
        "Wear" => Op::Wear {
            before: i(),
            eroded: o(),
        },
        "Deposition" => Op::Deposition {
            before: i(),
            eroded: o(),
        },
        "FlowAccumulation" => Op::FlowAccumulation { input: i() },
        "RiverCarve" => Op::RiverCarve {
            input: i(),
            threshold: 0.85,
            depth: 0.005,
        },
        "Slope" => Op::Slope {
            input: i(),
            min: 35.0,
            max: 90.0,
            blend: 5.0,
        },
        "Height" => Op::Height {
            input: i(),
            min: 0.5,
            max: 1.0,
            blend: 0.05,
        },
        "Curvature" => Op::Curvature { input: i() },
        _ => return None,
    })
}

/// The kind a node is (the name its RON gives it).
pub fn op_kind(op: &Op) -> &'static str {
    let text = ron::to_string(op).unwrap_or_default();
    node_kinds()
        .iter()
        .copied()
        .find(|kind| text.starts_with(kind) && text[kind.len()..].starts_with(['(', ' ']))
        .unwrap_or(match op {
            Op::Stamp { .. } => "Stamp",
            Op::Biomes { .. } => "Biomes",
            _ => "?",
        })
}

/// Adds a node after the last one, named `name` (made unique).
pub fn add_node(graph: &mut Graph, name: &str, op: Op) -> String {
    let mut unique = name.to_owned();
    let mut n = 2;
    while graph.nodes.iter().any(|node| node.name == unique) {
        unique = format!("{name}{n}");
        n += 1;
    }
    graph.nodes.push(Node {
        name: unique.clone(),
        op,
    });
    unique
}

/// Removes a node nothing reads.
pub fn remove_node(graph: &mut Graph, name: &str) -> Result<(), String> {
    let readers: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|node| Graph::node_inputs(&node.op).contains(&name))
        .map(|node| node.name.as_str())
        .collect();
    if !readers.is_empty() {
        return Err(format!("`{name}` is read by {}", readers.join(", ")));
    }
    let outputs = &graph.outputs;
    if outputs.height == name
        || outputs.splat.iter().any(|s| s.mask == name)
        || outputs.density.as_deref() == Some(name)
        || outputs.biome.as_deref() == Some(name)
        || outputs.flow.as_deref() == Some(name)
    {
        return Err(format!("`{name}` is one of the graph's outputs"));
    }
    graph.nodes.retain(|node| node.name != name);
    Ok(())
}

/// Renames a node and every wire and output naming it.
pub fn rename_node(graph: &mut Graph, from: &str, to: &str) -> Result<(), String> {
    if to.trim().is_empty() || graph.nodes.iter().any(|node| node.name == to) {
        return Err(format!("`{to}` is not a free name"));
    }
    for node in &mut graph.nodes {
        if node.name == from {
            node.name = to.to_owned();
        }
        for input in Graph::inputs_mut(&mut node.op) {
            if input == from {
                *input = to.to_owned();
            }
        }
    }
    let outputs = &mut graph.outputs;
    let fix = |name: &mut String| {
        if name == from {
            *name = to.to_owned();
        }
    };
    fix(&mut outputs.height);
    for splat in &mut outputs.splat {
        fix(&mut splat.mask);
    }
    for name in [&mut outputs.density, &mut outputs.biome, &mut outputs.flow]
        .into_iter()
        .flatten()
    {
        fix(name);
    }
    Ok(())
}

/// A generator's preview: a field over the whole terrain, made smaller, and an image of it.
#[derive(Debug, Clone)]
pub struct TerrainPreview {
    pub node: String,
    pub width: u32,
    pub height: u32,
    /// The node's values, `width × height`, row by row.
    pub values: Vec<f32>,
    /// Lit from the north-west as relief (a height) or grey (a mask), RGBA.
    pub image: ackee_engine::asset::ImageData,
    /// Whether the GPU evaluated it.
    pub gpu: bool,
    pub seconds: f32,
}

/// Evaluates `node` of a graph over its whole terrain for a preview `size` samples across (on
/// the GPU where there is one, held to the CPU's tolerance), with its stamps read from `dir`.
pub fn preview_graph(
    graph: &Graph,
    dir: &Path,
    node: &str,
    size: u32,
) -> Result<TerrainPreview, String> {
    let started = std::time::Instant::now();
    let images: Images = ackee_engine::terragen::stamp_images(graph, dir)?;
    let prepared = graph.prepare(&images)?;
    let terrain = graph.terrain_rect();
    let (fields, ran) = ackee_engine::terragen::gpu::preview(
        &prepared,
        terrain,
        &[node],
        ackee_engine::terragen::gpu::ToolDevice::Gpu,
        false,
    )?;
    let field = &fields[node];
    let step = (terrain.width as f32 / size.max(2) as f32).max(1.0);
    let (width, height) = (
        ((terrain.width as f32 / step) as u32).max(1),
        ((terrain.height as f32 / step) as u32).max(1),
    );
    let mut values = Vec::with_capacity((width * height) as usize);
    for z in 0..height {
        for x in 0..width {
            let (gx, gz) = (
                ((x as f32 * step) as usize).min(terrain.width - 1),
                ((z as f32 * step) as usize).min(terrain.height - 1),
            );
            values.push(field.get(gx, gz));
        }
    }
    let is_height = node == graph.outputs.height || {
        let index = graph.nodes.iter().position(|n| n.name == node);
        index.is_some_and(|i| {
            !matches!(
                graph.nodes[i].op,
                Op::Slope { .. }
                    | Op::Height { .. }
                    | Op::Curvature { .. }
                    | Op::Wear { .. }
                    | Op::Deposition { .. }
                    | Op::FlowAccumulation { .. }
                    | Op::Biomes { .. }
            )
        })
    };
    let at = |x: i64, z: i64| {
        values[(z.clamp(0, height as i64 - 1) as u32 * width + x.clamp(0, width as i64 - 1) as u32)
            as usize]
    };
    let relief = graph.height_range / (graph.spacing() * step);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for z in 0..height as i64 {
        for x in 0..width as i64 {
            let v = at(x, z);
            let colour = if is_height {
                // Lit from the north-west, over a ramp from green lowland to pale tops.
                let dx = (at(x + 1, z) - at(x - 1, z)) * relief;
                let dz = (at(x, z + 1) - at(x, z - 1)) * relief;
                let n = ackee_engine::core::math::Vec3::new(-dx, 2.0, -dz).normalize();
                let light = n
                    .dot(ackee_engine::core::math::Vec3::new(-0.5, 0.8, -0.4).normalize())
                    .max(0.0);
                let t = v.clamp(0.0, 1.0);
                let base = [0.25 + 0.6 * t, 0.42 + 0.4 * t, 0.2 + 0.65 * t];
                base.map(|c| (c * (0.35 + 0.75 * light)).clamp(0.0, 1.0))
            } else {
                [v.clamp(0.0, 1.0); 3]
            };
            rgba.extend(colour.map(|c| (c * 255.0).round() as u8));
            rgba.push(255);
        }
    }
    Ok(TerrainPreview {
        node: node.to_owned(),
        width,
        height,
        values,
        image: ackee_engine::asset::ImageData {
            width,
            height,
            rgba8: rgba,
        },
        gpu: ran.on_gpu(),
        seconds: started.elapsed().as_secs_f32(),
    })
}

// ----- The editor ----------------------------------------------------------------------------

impl Editor {
    /// A stack file, opened on first use: `file` as the stack names it (beside the terrain's
    /// manifest).
    fn terrain_file_entry(
        &mut self,
        entity: Entity,
        file: &str,
    ) -> Result<&mut OpenTerrainFile, String> {
        let manifest = self.terrain_manifest_path(entity)?;
        let path = manifest.parent().unwrap_or(Path::new("")).join(file);
        if !self.terrain_files.contains_key(&path) {
            let open = if file.ends_with(".terraingen.ron") {
                OpenTerrainFile::Graph(TerrainFile::open(&path)?)
            } else if file.ends_with(".scatter.ron") {
                OpenTerrainFile::Scatter(TerrainFile::open(&path)?)
            } else if file.ends_with(".rules.ron") {
                OpenTerrainFile::Rules(TerrainFile::open(&path)?)
            } else if file.ends_with(".spline.ron") {
                OpenTerrainFile::Spline(TerrainFile::open(&path)?)
            } else {
                return Err(format!("`{file}` is not a file a terrain's stack edits"));
            };
            self.terrain_files.insert(path.clone(), open);
        }
        Ok(self.terrain_files.get_mut(&path).expect("opened above"))
    }

    /// A generator graph of an entity's terrain's stack, open for editing.
    pub fn terrain_graph_file(
        &mut self,
        entity: Entity,
        file: &str,
    ) -> Result<&mut TerrainFile<Graph>, String> {
        match self.terrain_file_entry(entity, file)? {
            OpenTerrainFile::Graph(graph) => Ok(graph),
            _ => Err(format!("`{file}` is not a generator graph")),
        }
    }

    /// A scatter of an entity's terrain's stack, open for editing.
    pub fn terrain_scatter_file(
        &mut self,
        entity: Entity,
        file: &str,
    ) -> Result<&mut TerrainFile<Scatter>, String> {
        match self.terrain_file_entry(entity, file)? {
            OpenTerrainFile::Scatter(scatter) => Ok(scatter),
            _ => Err(format!("`{file}` is not a scatter")),
        }
    }

    /// A spline of an entity's terrain's stack, open for editing.
    pub fn terrain_spline_file(
        &mut self,
        entity: Entity,
        file: &str,
    ) -> Result<&mut TerrainFile<Spline>, String> {
        match self.terrain_file_entry(entity, file)? {
            OpenTerrainFile::Spline(spline) => Ok(spline),
            _ => Err(format!("`{file}` is not a spline")),
        }
    }

    /// Writes the stack files of an entity's terrain that were edited, and rebuilds the tiles
    /// they reach (one undo step). Returns the tiles that changed.
    pub fn apply_terrain_files(&mut self, entity: Entity) -> Result<Vec<(u32, u32)>, String> {
        let manifest = self.terrain_manifest_path(entity)?;
        let dir = manifest.parent().unwrap_or(Path::new("")).to_owned();
        let mut wrote = false;
        for (path, file) in &mut self.terrain_files {
            if path.starts_with(&dir) {
                wrote |= file.save()?;
            }
        }
        if !wrote {
            return Ok(Vec::new());
        }
        let stack = self.terrain_stack(entity)?;
        self.set_terrain_stack(entity, stack, "Apply terrain files")
    }

    /// The scene's colliders on an entity's terrain, as a scatter's obstacles (metres from the
    /// terrain's −X −Z corner).
    pub fn terrain_obstacles(
        &mut self,
        entity: Entity,
    ) -> Result<Vec<ackee_engine::terragen::scatter::ObstacleDesc>, String> {
        let desc = self
            .terrain_desc(entity)
            .ok_or("the entity has no terrain")?;
        let tiles = self.terrain_manifest(entity)?.tiles;
        let depth = desc.world_size * tiles.1 as f32 / tiles.0 as f32;
        Ok(ackee_engine::terragen::scatter::obstacles_from_scene(
            &self.document().entities,
            &desc.asset,
            depth,
        ))
    }

    /// The scene's tagged trigger volumes on an entity's terrain, as a scatter's tagged areas
    /// (Phase 54a; metres from the terrain's −X −Z corner).
    pub fn terrain_tag_areas(
        &mut self,
        entity: Entity,
    ) -> Result<Vec<ackee_engine::terragen::scatter::TagArea>, String> {
        let desc = self
            .terrain_desc(entity)
            .ok_or("the entity has no terrain")?;
        let tiles = self.terrain_manifest(entity)?.tiles;
        let depth = desc.world_size * tiles.1 as f32 / tiles.0 as f32;
        Ok(ackee_engine::terragen::scatter::areas_from_scene(
            &self.document().entities,
            &desc.asset,
            depth,
        ))
    }

    /// The full path of an entity's terrain's manifest.
    fn terrain_manifest_path(&mut self, entity: Entity) -> Result<PathBuf, String> {
        let desc = self
            .terrain_desc(entity)
            .ok_or("the entity has no terrain")?;
        Ok(self.asset_root().join(desc.asset))
    }

    /// Shows the brush where it would paint, as a ring projected onto the ground (a decal, on
    /// the tier that draws decals; the outline lines are drawn on both), or hides it (`None`).
    pub fn show_terrain_brush(&mut self, at: Option<(ackee_engine::core::math::Vec3, f32)>) {
        use ackee_engine::render::{Decal, Renderer};
        let Some((point, radius)) = at else {
            if let Some(entity) = self.terrain_brush_decal.take() {
                self.world.despawn(entity);
            }
            return;
        };
        let image = match self.terrain_brush_image {
            Some(image) => Some(image),
            None => {
                let ring = brush_ring_image();
                let image = self
                    .world
                    .resource_mut::<Renderer>()
                    .and_then(|renderer| renderer.decal_image(&ring, None));
                self.terrain_brush_image = image;
                image
            }
        };
        let Some(image) = image else {
            return;
        };
        let transform = ackee_engine::scene::Transform {
            translation: point,
            // A projector paints down its own −Z: turned to face down.
            rotation: ackee_engine::core::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            scale: ackee_engine::core::math::Vec3::new(
                radius * 2.0,
                radius * 2.0,
                radius.max(4.0) * 4.0,
            ),
        };
        let decal = Decal {
            desc: ackee_engine::render::decals::DecalDesc {
                base_color: [1.0, 0.85, 0.3, 0.9],
                color_blend: 1.0,
                surface_blend: 0.0,
                angle_fade: 80.0,
                edge_fade: 0.02,
                image: Some(image),
                ..Default::default()
            },
        };
        match self.terrain_brush_decal {
            Some(entity) if self.world.is_alive(entity) => {
                let _ = self.world.insert(entity, transform);
                let _ = self.world.insert(entity, decal);
            }
            _ => {
                let entity = self.world.spawn_bundle((transform, decal));
                self.terrain_brush_decal = Some(entity);
            }
        }
    }

    /// The brush's decal entity, while one is shown.
    pub fn terrain_brush_decal(&self) -> Option<Entity> {
        self.terrain_brush_decal
    }
}

/// A ring: what the brush decal paints, its alpha the ring and a faint fill inside.
fn brush_ring_image() -> ackee_engine::asset::ImageData {
    let size = 256u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (
                x as f32 + 0.5 - size as f32 * 0.5,
                y as f32 + 0.5 - size as f32 * 0.5,
            );
            let r = (dx * dx + dy * dy).sqrt() / (size as f32 * 0.5);
            let ring = (1.0 - ((r - 0.93).abs() / 0.04)).clamp(0.0, 1.0);
            let fill = if r < 0.9 { 0.12 } else { 0.0 };
            rgba.extend_from_slice(&[255, 255, 255, ((ring.max(fill)) * 255.0).round() as u8]);
        }
    }
    ackee_engine::asset::ImageData {
        width: size,
        height: size,
        rgba8: rgba,
    }
}

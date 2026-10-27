//! A material graph compiled to a program: a list of value instructions in the order they
//! run, each at most four floats wide, with the graph's parameters, textures and outputs.
//!
//! The WGSL generator ([`crate::wgsl`]) and the CPU evaluator ([`crate::eval`]) both read this
//! one program, which is what lets a test hold one against the other: there is no second
//! description of what a node means to drift.
//!
//! Compiling resolves everything that is known when the material is cooked: static switches
//! take one branch, material functions and layers are inlined, only what an output reaches
//! is kept, and a node the tier cannot build is refused with its reason.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ackee_graph::registry::{
    MaterialDomain, MaterialNode, MaterialPin, custom_input, material_node, material_pins,
    setting_names,
};
use ackee_graph::{GraphAsset, Node, NodeId, PropertyLiteral};

/// An instruction's index in [`Program::instructions`].
pub type Ref = u32;

/// Which tier a program is compiled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tier {
    #[default]
    Full,
    Downlevel,
}

impl Tier {
    /// How many sampled textures a material may bind on this tier: the material group's share
    /// of the fragment stage's budget. The Downlevel tier is promised sixteen and its frame
    /// group takes nine (`ackee_render::testing`), which leaves the seven slots every material
    /// has; the Full tier adds the layer, height and detail-normal slots.
    pub const fn texture_slots(self) -> usize {
        match self {
            Self::Full => 10,
            Self::Downlevel => 7,
        }
    }
}

/// The renderer's material texture slots, in slot order: what a graph's texture parameters
/// are bound to. A parameter named after a slot takes that slot (so a template converted to a
/// graph binds its maps where the template did); the rest fill the free ones in the order
/// they appear.
pub const TEXTURE_SLOTS: [&str; 10] = [
    "base_color",
    "normal",
    "metallic_roughness",
    "occlusion",
    "emissive",
    "clearcoat",
    "sheen",
    "layer",
    "height",
    "detail_normal",
];

/// The most scalar and vector parameters one graph has: the size of the parameter block a
/// material's uniform carries.
pub const MAX_PARAMETERS: usize = 32;
/// The most global (Phase 19) parameters one graph reads.
pub const MAX_GLOBALS: usize = 8;
/// The most custom WGSL nodes one graph has.
pub const MAX_CUSTOM: usize = 16;
/// How far a world-position offset may move a vertex, in metres: the bound the vertex stage
/// clamps to, and what culling bounds are grown by.
pub const MAX_WORLD_OFFSET: f32 = 1.0;
/// How deep material functions may nest.
const MAX_FUNCTION_DEPTH: usize = 16;

/// What the point being shaded is, as a graph reads it. Filled by the pass that runs the
/// graph (`GraphContext` in the WGSL library).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    TexCoord0,
    TexCoord1,
    WorldPosition,
    VertexNormal,
    ViewDirection,
    CameraPosition,
    VertexColor,
    PaintWeights,
    Time,
    ScreenPosition,
    PixelDepth,
    /// The view direction in the surface's tangent frame, which parallax walks along.
    ViewTangent,
}

impl Input {
    pub const fn width(self) -> u8 {
        match self {
            Self::TexCoord0 | Self::TexCoord1 | Self::ScreenPosition => 2,
            Self::Time | Self::PixelDepth => 1,
            Self::VertexColor | Self::PaintWeights => 4,
            _ => 3,
        }
    }

    /// Its field in `GraphContext`.
    pub const fn field(self) -> &'static str {
        match self {
            Self::TexCoord0 => "uv",
            Self::TexCoord1 => "uv1",
            Self::WorldPosition => "world_position",
            Self::VertexNormal => "geometry_normal",
            Self::ViewDirection => "to_eye",
            Self::CameraPosition => "camera_position",
            Self::VertexColor => "vertex_color",
            Self::PaintWeights => "paint",
            Self::Time => "time",
            Self::ScreenPosition => "screen_uv",
            Self::PixelDepth => "view_depth",
            Self::ViewTangent => "view_tangent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unary {
    Saturate,
    OneMinus,
    Abs,
    Floor,
    Frac,
    Sqrt,
    Sin,
    Cos,
    Normalize,
    Length,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Pow,
    Step,
    Dot,
    Distance,
    Cross,
}

/// Where a texture sample's coordinate comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleUv {
    /// The mesh's UV set: the material's own mapping applies (which UV set each map uses and
    /// its texture transform), and the mip comes from the mesh UV's derivatives. This is how a
    /// template samples its maps.
    Mesh(u8),
    /// A coordinate that is the mesh's moved within the surface (a parallax walk): mapped as
    /// the mesh's is.
    Mapped(Ref),
    /// A coordinate of the graph's own, whose mip comes from its own derivatives.
    Own(Ref),
}

/// One instruction.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Const([f32; 4]),
    Input(Input),
    /// A scalar or vector parameter, by index into [`Program::parameters`].
    Param(u16),
    /// A global parameter, by index into [`Program::globals`].
    Global(u16),
    /// Components of a value, by index; 4 is a zero and 5 a one, for widening.
    Swizzle(Ref, [u8; 4]),
    /// Values joined into one vector, in order.
    Compose(Vec<Ref>),
    Unary(Unary, Ref),
    Binary(Binary, Ref, Ref),
    /// `a + (b - a) * t`.
    Lerp(Ref, Ref, Ref),
    Clamp(Ref, Ref, Ref),
    SmoothStep(Ref, Ref, Ref),
    /// `greater` where `a > b`, else `otherwise`.
    Select {
        a: Ref,
        b: Ref,
        greater: Ref,
        otherwise: Ref,
    },
    Sample {
        texture: u16,
        uv: SampleUv,
    },
    Triplanar {
        texture: u16,
        position: Ref,
        normal: Ref,
        scale: Ref,
        sharpness: Ref,
    },
    WorldAligned {
        texture: u16,
        position: Ref,
        scale: Ref,
    },
    Parallax {
        texture: u16,
        uv: Ref,
        scale: Ref,
    },
    DetailNormal {
        texture: u16,
        normal: Ref,
        uv: Ref,
        scale: Ref,
        strength: Ref,
    },
    Noise {
        position: Ref,
        scale: Ref,
        octaves: u8,
    },
    SceneColor {
        offset: Ref,
    },
    DepthFade {
        distance: Ref,
    },
    Wetness,
    /// The dynamic GI's irradiance at the point (the Full tier's).
    Irradiance,
    Custom {
        index: u16,
        args: Vec<Ref>,
    },
}

/// An instruction and how wide its value is.
#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    pub op: Op,
    pub width: u8,
}

/// A scalar or vector parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    /// Whether it is a vector (four floats) rather than a scalar (one).
    pub vector: bool,
    pub default: [f32; 4],
}

/// A texture parameter and the slot it is bound to.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureParameter {
    pub name: String,
    /// What it holds unless an instance sets it.
    pub default: Option<String>,
    pub srgb: bool,
    /// Its slot, an index into [`TEXTURE_SLOTS`]. Slots are given out as the Full tier's ten
    /// are, on both tiers, so a material binds the same textures whichever tier draws it.
    pub slot: u8,
    /// Whether this tier samples it: the Downlevel tier's parallax and detail normal pass
    /// through, and the textures only they read are bound and never sampled.
    pub sampled: bool,
}

/// A custom WGSL node's function.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomFunction {
    pub code: String,
    pub inputs: Vec<(String, u8)>,
    pub output: u8,
}

/// How a surface blends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Blend {
    #[default]
    Opaque,
    Masked,
    Translucent,
}

/// What a surface graph's output node says beyond its pins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceSettings {
    pub blend: Blend,
    pub unlit: bool,
    pub two_sided: bool,
    pub alpha_cutoff: f32,
    /// A post-process graph's stage: after the tonemapper rather than before it.
    pub after_tonemap: bool,
}

impl Default for SurfaceSettings {
    fn default() -> Self {
        Self {
            blend: Blend::Opaque,
            unlit: false,
            two_sided: false,
            alpha_cutoff: 0.5,
            after_tonemap: false,
        }
    }
}

/// A compiled material graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub domain: MaterialDomain,
    pub tier: Tier,
    pub instructions: Vec<Instruction>,
    /// Every output pin of the output node, in the node's order, and the value it takes.
    pub outputs: Vec<(String, Ref)>,
    /// The output pins something is wired to (the rest hold the node's value or default).
    pub wired: BTreeSet<String>,
    pub parameters: Vec<Parameter>,
    pub textures: Vec<TextureParameter>,
    pub globals: Vec<String>,
    pub custom: Vec<CustomFunction>,
    pub settings: SurfaceSettings,
}

impl Program {
    pub fn output(&self, name: &str) -> Option<Ref> {
        self.outputs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| *r)
    }

    /// Whether an output pin has a wire into it.
    pub fn is_wired(&self, name: &str) -> bool {
        self.wired.contains(name)
    }

    /// The instructions `roots` depend on, themselves included, in program order.
    pub fn reached_from(&self, roots: &[Ref]) -> Vec<Ref> {
        let mut seen = vec![false; self.instructions.len()];
        let mut stack: Vec<Ref> = roots.to_vec();
        while let Some(r) = stack.pop() {
            if std::mem::replace(&mut seen[r as usize], true) {
                continue;
            }
            stack.extend(operands(&self.instructions[r as usize].op));
        }
        (0..self.instructions.len() as Ref)
            .filter(|&r| seen[r as usize])
            .collect()
    }

    /// A texture parameter by name.
    pub fn texture(&self, name: &str) -> Option<&TextureParameter> {
        self.textures.iter().find(|t| t.name == name)
    }

    /// A scalar or vector parameter's index by name.
    pub fn parameter(&self, name: &str) -> Option<usize> {
        self.parameters.iter().position(|p| p.name == name)
    }
}

/// The values an instruction reads.
pub fn operands(op: &Op) -> Vec<Ref> {
    match op {
        Op::Const(_)
        | Op::Input(_)
        | Op::Param(_)
        | Op::Global(_)
        | Op::Wetness
        | Op::Irradiance
        | Op::Sample {
            uv: SampleUv::Mesh(_),
            ..
        } => Vec::new(),
        Op::Sample {
            uv: SampleUv::Mapped(r) | SampleUv::Own(r),
            ..
        }
        | Op::Swizzle(r, _)
        | Op::Unary(_, r)
        | Op::SceneColor { offset: r }
        | Op::DepthFade { distance: r } => vec![*r],
        Op::Compose(parts) => parts.clone(),
        Op::Custom { args, .. } => args.clone(),
        Op::Binary(_, a, b) => vec![*a, *b],
        Op::Lerp(a, b, c) | Op::Clamp(a, b, c) | Op::SmoothStep(a, b, c) => vec![*a, *b, *c],
        Op::Select {
            a,
            b,
            greater,
            otherwise,
        } => vec![*a, *b, *greater, *otherwise],
        Op::Triplanar {
            position,
            normal,
            scale,
            sharpness,
            ..
        } => vec![*position, *normal, *scale, *sharpness],
        Op::WorldAligned {
            position, scale, ..
        } => vec![*position, *scale],
        Op::Parallax { uv, scale, .. } => vec![*uv, *scale],
        Op::DetailNormal {
            normal,
            uv,
            scale,
            strength,
            ..
        } => vec![*normal, *uv, *scale, *strength],
        Op::Noise {
            position, scale, ..
        } => vec![*position, *scale],
    }
}

/// A compile error, at the node it is about where there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    /// The graph file (empty for the graph being compiled) and node.
    pub at: Option<(String, NodeId)>,
    pub message: String,
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.at {
            Some((file, node)) if file.is_empty() => write!(f, "node {node}: {}", self.message),
            Some((file, node)) => write!(f, "{file}, node {node}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for CompileError {}

/// Loads a material graph by its path relative to the asset root: for functions and layers.
pub type Loader<'a> = &'a dyn Fn(&str) -> Result<GraphAsset, String>;

/// What a compile is for.
#[derive(Clone, Copy)]
#[allow(missing_debug_implementations)]
pub struct CompileOptions<'a> {
    pub tier: Tier,
    /// Static switches set by the instance, by name; a switch it does not set takes the
    /// node's default.
    pub switches: &'a BTreeMap<String, bool>,
    pub loader: Loader<'a>,
}

/// Compiles a material graph for a tier.
pub fn compile(asset: &GraphAsset, options: CompileOptions<'_>) -> Result<Program, CompileError> {
    if !asset.is_material() {
        return Err(error(None, "not a material graph"));
    }
    let [graph] = asset.event_graphs.as_slice() else {
        return Err(error(None, "a material graph has one graph of values"));
    };
    // The domain is the output node's: a function graph (Function Outputs) takes any node,
    // since what it may hold is decided where it is placed.
    let domain = graph
        .nodes
        .iter()
        .filter(|n| MaterialDomain::of_output(&n.key).is_some())
        .min_by_key(|n| n.id)
        .and_then(|n| MaterialDomain::of_output(&n.key))
        .unwrap_or(MaterialDomain::Function);
    let mut builder = Builder {
        options,
        domain,
        instructions: Vec::new(),
        dedup: HashMap::new(),
        parameters: Vec::new(),
        textures: Vec::new(),
        globals: Vec::new(),
        custom: Vec::new(),
        stack: Vec::new(),
    };
    let scope = Scope::new(String::new(), graph, BTreeMap::new())?;
    let output = graph
        .nodes
        .iter()
        .filter(|n| MaterialDomain::of_output(&n.key).is_some())
        .min_by_key(|n| n.id)
        .ok_or_else(|| error(None, "a material graph needs an output node"))?;
    let domain = MaterialDomain::of_output(&output.key).expect("filtered above");
    let mut outputs = Vec::new();
    let mut wired = BTreeSet::new();
    let mut settings = SurfaceSettings::default();
    let mut memo = HashMap::new();
    if domain == MaterialDomain::Function {
        // A function compiled on its own (for its preview): each output node is an output.
        let mut nodes: Vec<&Node> = graph
            .nodes
            .iter()
            .filter(|n| n.key == "material.FunctionOutput")
            .collect();
        nodes.sort_by_key(|n| n.id);
        for node in nodes {
            let name = text(node, "name").unwrap_or_else(|| "Out".to_owned());
            if scope.wire(node.id, "In").is_some() {
                wired.insert(name.clone());
            }
            let value = builder.input(&scope, node, "In", MaterialPin::Any, [0.0; 4], &mut memo)?;
            outputs.push((name, value));
        }
    } else {
        let entry = material_node(&output.key).expect("an output node");
        settings = surface_settings(output)?;
        for (name, pin, default) in entry.inputs {
            if scope.wire(output.id, name).is_some() {
                wired.insert((*name).to_owned());
            }
            let value = builder.input(&scope, output, name, *pin, *default, &mut memo)?;
            let value = builder.coerce(value, pin.width() as u8);
            outputs.push(((*name).to_owned(), value));
        }
    }
    let program = Program {
        domain,
        tier: options.tier,
        instructions: builder.instructions,
        outputs,
        wired,
        parameters: builder.parameters,
        textures: builder.textures,
        globals: builder.globals,
        custom: builder.custom,
        settings,
    };
    let sampled = program.textures.iter().filter(|t| t.sampled).count();
    let budget = options.tier.texture_slots();
    if sampled > budget {
        return Err(error(
            None,
            match options.tier {
                Tier::Downlevel => format!(
                    "the graph samples {sampled} textures and the Downlevel tier gives a \
                     material {budget} of its 16 sampled textures (the frame's lights, shadows \
                     and sky take the other 9)"
                ),
                Tier::Full => format!(
                    "the graph samples {sampled} textures and a material has {budget} slots"
                ),
            },
        ));
    }
    if let Some(texture) = program
        .textures
        .iter()
        .find(|t| t.sampled && usize::from(t.slot) >= budget)
    {
        return Err(error(
            None,
            format!(
                "`{}` is bound to the {} slot, which the Downlevel tier does not have: name it \
                 after one of the first seven slots, or leave it to a parallax or detail normal",
                texture.name,
                TEXTURE_SLOTS[usize::from(texture.slot)]
            ),
        ));
    }
    Ok(program)
}

fn error(at: Option<(String, NodeId)>, message: impl Into<String>) -> CompileError {
    CompileError {
        at,
        message: message.into(),
    }
}

fn surface_settings(node: &Node) -> Result<SurfaceSettings, CompileError> {
    let mut settings = SurfaceSettings::default();
    if let Some(blend) = text(node, "blend") {
        settings.blend = match blend.as_str() {
            "Opaque" => Blend::Opaque,
            "Masked" => Blend::Masked,
            "Translucent" => Blend::Translucent,
            other => {
                return Err(error(
                    Some((String::new(), node.id)),
                    format!("`{other}` is not a blend mode"),
                ));
            }
        };
    }
    settings.unlit = text(node, "shading").as_deref() == Some("Unlit");
    settings.two_sided = flag(node, "two_sided").unwrap_or(false);
    if let Some(cutoff) = number(node, "alpha_cutoff") {
        settings.alpha_cutoff = cutoff as f32;
    }
    settings.after_tonemap = text(node, "stage").as_deref() == Some("AfterTonemap");
    Ok(settings)
}

fn text(node: &Node, name: &str) -> Option<String> {
    match node.settings.get(name)? {
        PropertyLiteral::Text(t) => Some(t.clone()),
        _ => None,
    }
}

fn number(node: &Node, name: &str) -> Option<f64> {
    match node.settings.get(name)? {
        PropertyLiteral::Number(n) => Some(*n),
        _ => None,
    }
}

fn flag(node: &Node, name: &str) -> Option<bool> {
    match node.settings.get(name)? {
        PropertyLiteral::Bool(b) => Some(*b),
        _ => None,
    }
}

fn literal_floats(literal: &PropertyLiteral) -> Option<[f32; 4]> {
    let value = literal_floats_any(literal)?;
    value.iter().all(|x| x.is_finite()).then_some(value)
}

fn literal_floats_any(literal: &PropertyLiteral) -> Option<[f32; 4]> {
    match literal {
        PropertyLiteral::Number(n) => Some([*n as f32, 0.0, 0.0, 0.0]),
        PropertyLiteral::Bool(b) => Some([f32::from(u8::from(*b)), 0.0, 0.0, 0.0]),
        PropertyLiteral::Vector(v) if (1..=4).contains(&v.len()) => {
            let mut out = [0.0; 4];
            for (o, x) in out.iter_mut().zip(v) {
                *o = *x as f32;
            }
            Some(out)
        }
        PropertyLiteral::List(items) if (1..=4).contains(&items.len()) => {
            let mut out = [0.0; 4];
            for (o, item) in out.iter_mut().zip(items) {
                *o = match item {
                    PropertyLiteral::Number(n) => *n as f32,
                    _ => return None,
                };
            }
            Some(out)
        }
        _ => None,
    }
}

fn literal_width(literal: &PropertyLiteral) -> u8 {
    match literal {
        PropertyLiteral::Vector(v) => v.len().clamp(1, 4) as u8,
        PropertyLiteral::List(v) => v.len().clamp(1, 4) as u8,
        _ => 1,
    }
}

/// One graph being read: the top one, or a function inlined into it, with the values its
/// Function Inputs are bound to.
struct Scope<'g> {
    file: String,
    nodes: HashMap<NodeId, &'g Node>,
    /// The wire into each input: (to node, to pin) -> (from node, from pin).
    wires: HashMap<(NodeId, String), (NodeId, String)>,
    /// A function's arguments, by input name.
    arguments: BTreeMap<String, Ref>,
}

impl<'g> Scope<'g> {
    fn new(
        file: String,
        graph: &'g ackee_graph::EventGraph,
        arguments: BTreeMap<String, Ref>,
    ) -> Result<Self, CompileError> {
        let nodes: HashMap<NodeId, &Node> = graph.nodes.iter().map(|n| (n.id, n)).collect();
        let mut wires = HashMap::new();
        for link in &graph.links {
            if !nodes.contains_key(&link.from.0) || !nodes.contains_key(&link.to.0) {
                return Err(error(
                    None,
                    format!("{file}: a wire joins a node that is not there"),
                ));
            }
            if wires
                .insert(
                    (link.to.0, link.to.1.clone()),
                    (link.from.0, link.from.1.clone()),
                )
                .is_some()
            {
                return Err(error(
                    Some((file.clone(), link.to.0)),
                    format!("two wires reach `{}`", link.to.1),
                ));
            }
        }
        Ok(Self {
            file,
            nodes,
            wires,
            arguments,
        })
    }

    fn wire(&self, node: NodeId, pin: &str) -> Option<&(NodeId, String)> {
        self.wires.get(&(node, pin.to_owned()))
    }

    fn at(&self, node: NodeId) -> Option<(String, NodeId)> {
        Some((self.file.clone(), node))
    }
}

/// What an output of a node evaluated to, memoised per scope.
type Memo = HashMap<(NodeId, String), Ref>;

struct Builder<'a> {
    options: CompileOptions<'a>,
    /// The domain being compiled: the nodes a graph may hold depend on it.
    domain: MaterialDomain,
    instructions: Vec<Instruction>,
    /// Identical instructions share one, so a value read by many nodes is computed once.
    dedup: HashMap<String, Ref>,
    parameters: Vec<Parameter>,
    textures: Vec<TextureParameter>,
    globals: Vec<String>,
    custom: Vec<CustomFunction>,
    /// The function files being inlined, outermost first: a function may not place itself.
    stack: Vec<String>,
}

impl Builder<'_> {
    fn push(&mut self, op: Op, width: u8) -> Ref {
        let key = format!("{op:?}/{width}");
        if let Some(&r) = self.dedup.get(&key) {
            return r;
        }
        let r = self.instructions.len() as Ref;
        self.instructions.push(Instruction { op, width });
        self.dedup.insert(key, r);
        r
    }

    fn width(&self, r: Ref) -> u8 {
        self.instructions[r as usize].width
    }

    fn constant(&mut self, value: [f32; 4], width: u8) -> Ref {
        // A value no WGSL literal can say is taken as zero (the compile refuses it first where
        // it came from a node: see `literal_floats`).
        let value = value.map(|x| if x.is_finite() { x } else { 0.0 });
        let mut v = [0.0; 4];
        v[..width as usize].copy_from_slice(&value[..width as usize]);
        self.push(Op::Const(v), width)
    }

    fn scalar(&mut self, value: f32) -> Ref {
        self.constant([value, 0.0, 0.0, 0.0], 1)
    }

    /// `r` at `width` components: a scalar is repeated, a wider vector keeps its leading
    /// components, and a narrower one is padded with zeros (and a one for alpha).
    fn coerce(&mut self, r: Ref, width: u8) -> Ref {
        let from = self.width(r);
        if from == width {
            return r;
        }
        let mut lanes = [0u8; 4];
        for (i, lane) in lanes.iter_mut().enumerate().take(width as usize) {
            *lane = if from == 1 {
                0
            } else if (i as u8) < from {
                i as u8
            } else if i == 3 {
                5
            } else {
                4
            };
        }
        self.push(Op::Swizzle(r, lanes), width)
    }

    fn swizzle(&mut self, r: Ref, lanes: &[u8]) -> Ref {
        let mut all = [0u8; 4];
        all[..lanes.len()].copy_from_slice(lanes);
        self.push(Op::Swizzle(r, all), lanes.len() as u8)
    }

    fn unary(&mut self, op: Unary, a: Ref) -> Ref {
        let width = match op {
            Unary::Length => 1,
            _ => self.width(a),
        };
        self.push(Op::Unary(op, a), width)
    }

    /// A component-wise binary op, both sides at the wider width.
    fn binary(&mut self, op: Binary, a: Ref, b: Ref) -> Ref {
        match op {
            Binary::Dot | Binary::Distance => {
                let w = self.width(a).max(self.width(b));
                let a = self.coerce(a, w);
                let b = self.coerce(b, w);
                self.push(Op::Binary(op, a, b), 1)
            }
            Binary::Cross => {
                let a = self.coerce(a, 3);
                let b = self.coerce(b, 3);
                self.push(Op::Binary(op, a, b), 3)
            }
            _ => {
                let (wa, wb) = (self.width(a), self.width(b));
                let w = wa.max(wb);
                // A scalar beside a vector stays a scalar for the four operators WGSL takes
                // a vector and a scalar for, which is how a hand-written shader writes it.
                let keep_scalar =
                    matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div);
                let a = if keep_scalar && wa == 1 {
                    a
                } else {
                    self.coerce(a, w)
                };
                let b = if keep_scalar && wb == 1 {
                    b
                } else {
                    self.coerce(b, w)
                };
                self.push(Op::Binary(op, a, b), w)
            }
        }
    }

    fn widest(&mut self, values: &[Ref]) -> (u8, Vec<Ref>) {
        let w = values.iter().map(|&r| self.width(r)).max().unwrap_or(1);
        let out = values.iter().map(|&r| self.coerce(r, w)).collect();
        (w, out)
    }

    fn texture(&mut self, scope: &Scope<'_>, node: &Node) -> Result<u16, CompileError> {
        self.texture_sampled(scope, node, true)
    }

    /// A texture parameter, and whether this tier samples it.
    fn texture_sampled(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        sampled: bool,
    ) -> Result<u16, CompileError> {
        let name = text(node, "texture")
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                error(
                    scope.at(node.id),
                    "a texture node names its texture parameter",
                )
            })?;
        let default = text(node, "default").filter(|d| !d.is_empty());
        let srgb = flag(node, "srgb").unwrap_or(false);
        if let Some(index) = self.textures.iter().position(|t| t.name == name) {
            let existing = &mut self.textures[index];
            if existing.srgb != srgb {
                return Err(error(
                    scope.at(node.id),
                    format!("`{name}` is sampled both as sRGB and as linear"),
                ));
            }
            if existing.default.is_none() {
                existing.default = default;
            }
            existing.sampled |= sampled;
            return Ok(index as u16);
        }
        let slots = Tier::Full.texture_slots();
        let taken: BTreeSet<u8> = self.textures.iter().map(|t| t.slot).collect();
        let preferred = TEXTURE_SLOTS
            .iter()
            .position(|s| *s == name)
            .filter(|&s| s < slots && !taken.contains(&(s as u8)));
        let slot = preferred
            .or_else(|| (0..slots).find(|s| !taken.contains(&(*s as u8))))
            .unwrap_or(slots) as u8;
        self.textures.push(TextureParameter {
            name,
            default,
            srgb,
            slot,
            sampled,
        });
        Ok((self.textures.len() - 1) as u16)
    }

    fn parameter(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        vector: bool,
    ) -> Result<Ref, CompileError> {
        let name = text(node, "name")
            .filter(|n| !n.is_empty())
            .ok_or_else(|| error(scope.at(node.id), "a parameter needs a name"))?;
        let default = node
            .settings
            .get("default")
            .and_then(literal_floats)
            .unwrap_or(if vector {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                [0.0; 4]
            });
        let index = match self.parameters.iter().position(|p| p.name == name) {
            Some(index) if self.parameters[index].vector != vector => {
                return Err(error(
                    scope.at(node.id),
                    format!("`{name}` is a scalar parameter and a vector one"),
                ));
            }
            Some(index) => index,
            None => {
                if self.parameters.len() == MAX_PARAMETERS {
                    return Err(error(
                        scope.at(node.id),
                        format!("a graph has at most {MAX_PARAMETERS} parameters"),
                    ));
                }
                self.parameters.push(Parameter {
                    name,
                    vector,
                    default,
                });
                self.parameters.len() - 1
            }
        };
        Ok(self.push(Op::Param(index as u16), if vector { 4 } else { 1 }))
    }

    /// The value reaching input `pin` of `node`: its wire, else the value set on the node,
    /// else the pin's default (some pins default to what the point is: a UV, the world
    /// position, the time).
    fn input(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        pin: &str,
        kind: MaterialPin,
        default: [f32; 4],
        memo: &mut Memo,
    ) -> Result<Ref, CompileError> {
        if let Some((from, output)) = scope.wire(node.id, pin) {
            let (from, output) = (*from, output.clone());
            return self.output(scope, from, &output, memo);
        }
        if let Some(literal) = node.pins.get(pin) {
            let value = literal_floats(literal).ok_or_else(|| {
                error(
                    scope.at(node.id),
                    format!("`{pin}` holds a number or a vector"),
                )
            })?;
            let width = match kind {
                MaterialPin::Any => literal_width(literal),
                _ => kind.width() as u8,
            };
            return Ok(self.constant(value, width));
        }
        if let Some(input) = default_input(&node.key, pin) {
            return Ok(match input {
                Input::TexCoord0 => {
                    let channel = number(node, "channel").unwrap_or(0.0);
                    self.push(
                        Op::Input(if channel >= 0.5 {
                            Input::TexCoord1
                        } else {
                            Input::TexCoord0
                        }),
                        2,
                    )
                }
                other => self.push(Op::Input(other), other.width()),
            });
        }
        Ok(self.constant(default, kind.width() as u8))
    }

    /// The value of output `pin` of node `id`.
    fn output(
        &mut self,
        scope: &Scope<'_>,
        id: NodeId,
        pin: &str,
        memo: &mut Memo,
    ) -> Result<Ref, CompileError> {
        if let Some(&r) = memo.get(&(id, pin.to_owned())) {
            return Ok(r);
        }
        let node = *scope
            .nodes
            .get(&id)
            .ok_or_else(|| error(None, "a wire comes from a node that is not there"))?;
        let entry = material_node(&node.key).ok_or_else(|| {
            error(
                scope.at(id),
                format!("`{}` is not a material node", node.key),
            )
        })?;
        if self.domain != MaterialDomain::Function && entry.domains & self.domain.bit() == 0 {
            return Err(error(
                scope.at(id),
                format!(
                    "`{}` has no meaning in a {} graph",
                    entry.title,
                    self.domain.label()
                ),
            ));
        }
        // A post effect's Scene Color is the picture at its stage, which both tiers have.
        let post_picture =
            self.domain == MaterialDomain::PostProcess && name_is(node, "SceneColor");
        if let Some(why) = entry.full_only
            && self.options.tier == Tier::Downlevel
            && !post_picture
        {
            return Err(error(
                scope.at(id),
                format!("the Downlevel tier cannot build `{}`: {why}", entry.title),
            ));
        }
        let (_, outputs) = material_pins(entry, &node.settings);
        if !outputs.iter().any(|(name, _)| name == pin) {
            return Err(error(
                scope.at(id),
                format!("`{}` has no output `{pin}`", entry.title),
            ));
        }
        let r = self.node(scope, node, entry, pin, memo)?;
        memo.insert((id, pin.to_owned()), r);
        Ok(r)
    }

    fn arg(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        entry: &MaterialNode,
        pin: &str,
        memo: &mut Memo,
    ) -> Result<Ref, CompileError> {
        let (kind, default) = entry
            .inputs
            .iter()
            .find(|(name, ..)| *name == pin)
            .map(|(_, kind, default)| (*kind, *default))
            .unwrap_or((MaterialPin::Any, [0.0; 4]));
        let r = self.input(scope, node, pin, kind, default, memo)?;
        Ok(match kind {
            MaterialPin::Any => r,
            fixed => self.coerce(r, fixed.width() as u8),
        })
    }

    fn node(
        &mut self,
        scope: &Scope<'_>,
        node: &Node,
        entry: &MaterialNode,
        pin: &str,
        memo: &mut Memo,
    ) -> Result<Ref, CompileError> {
        let name = &entry.key["material.".len()..];
        let a = |b: &mut Self, p: &str, memo: &mut Memo| b.arg(scope, node, entry, p, memo);
        let rgba = |b: &mut Self, v: Ref, pin: &str| -> Ref {
            match pin {
                "RGB" => b.swizzle(v, &[0, 1, 2]),
                "RG" => b.swizzle(v, &[0, 1]),
                "R" | "X" => b.swizzle(v, &[0]),
                "G" => b.swizzle(v, &[1]),
                "B" => b.swizzle(v, &[2]),
                "A" => b.swizzle(v, &[3]),
                _ => v,
            }
        };
        Ok(match name {
            "TexCoord" => {
                let channel = number(node, "channel").unwrap_or(0.0);
                let input = if channel >= 0.5 {
                    Input::TexCoord1
                } else {
                    Input::TexCoord0
                };
                self.push(Op::Input(input), 2)
            }
            "WorldPosition" => self.push(Op::Input(Input::WorldPosition), 3),
            "VertexNormal" => self.push(Op::Input(Input::VertexNormal), 3),
            "ViewDirection" => self.push(Op::Input(Input::ViewDirection), 3),
            "CameraPosition" => self.push(Op::Input(Input::CameraPosition), 3),
            "Time" => self.push(Op::Input(Input::Time), 1),
            "ScreenPosition" => self.push(Op::Input(Input::ScreenPosition), 2),
            "PixelDepth" => self.push(Op::Input(Input::PixelDepth), 1),
            "VertexColor" => {
                let v = self.push(Op::Input(Input::VertexColor), 4);
                rgba(self, v, pin)
            }
            "PaintWeights" => {
                let v = self.push(Op::Input(Input::PaintWeights), 4);
                rgba(self, v, pin)
            }
            "SceneColor" => {
                let offset = a(self, "Offset", memo)?;
                self.push(Op::SceneColor { offset }, 3)
            }
            "DepthFade" => {
                let distance = a(self, "FadeDistance", memo)?;
                self.push(Op::DepthFade { distance }, 1)
            }
            "Wetness" => self.push(Op::Wetness, 1),
            "DynamicIrradiance" => self.push(Op::Irradiance, 3),
            "ScalarParameter" => self.parameter(scope, node, false)?,
            "VectorParameter" => {
                let v = self.parameter(scope, node, true)?;
                rgba(self, v, pin)
            }
            "GlobalParameter" => {
                let global = text(node, "name")
                    .filter(|n| !n.is_empty())
                    .ok_or_else(|| error(scope.at(node.id), "a global parameter needs a name"))?;
                let index = match self.globals.iter().position(|g| *g == global) {
                    Some(index) => index,
                    None => {
                        if self.globals.len() == MAX_GLOBALS {
                            return Err(error(
                                scope.at(node.id),
                                format!("a graph reads at most {MAX_GLOBALS} global parameters"),
                            ));
                        }
                        self.globals.push(global);
                        self.globals.len() - 1
                    }
                };
                let v = self.push(Op::Global(index as u16), 4);
                rgba(self, v, pin)
            }
            "StaticSwitch" => {
                let switch = text(node, "name").unwrap_or_default();
                let on = self
                    .options
                    .switches
                    .get(&switch)
                    .copied()
                    .or_else(|| flag(node, "default"))
                    .unwrap_or(false);
                a(self, if on { "True" } else { "False" }, memo)?
            }
            "TextureSample" => {
                let texture = self.texture(scope, node)?;
                let uv = match scope.wire(node.id, "UV") {
                    None if !node.pins.contains_key("UV") => {
                        let channel = number(node, "channel").unwrap_or(0.0);
                        SampleUv::Mesh(u8::from(channel >= 0.5))
                    }
                    _ => {
                        let uv = a(self, "UV", memo)?;
                        let parallaxed =
                            matches!(self.instructions[uv as usize].op, Op::Parallax { .. })
                                || matches!(
                                    self.instructions[uv as usize].op,
                                    Op::Input(Input::TexCoord0)
                                );
                        if parallaxed {
                            SampleUv::Mapped(uv)
                        } else {
                            SampleUv::Own(uv)
                        }
                    }
                };
                let v = self.push(Op::Sample { texture, uv }, 4);
                rgba(self, v, pin)
            }
            "TriplanarSample" => {
                let texture = self.texture(scope, node)?;
                let position = self.push(Op::Input(Input::WorldPosition), 3);
                let normal = self.push(Op::Input(Input::VertexNormal), 3);
                let scale = a(self, "Scale", memo)?;
                let sharpness = a(self, "Sharpness", memo)?;
                let v = self.push(
                    Op::Triplanar {
                        texture,
                        position,
                        normal,
                        scale,
                        sharpness,
                    },
                    4,
                );
                rgba(self, v, pin)
            }
            "WorldAlignedSample" => {
                let texture = self.texture(scope, node)?;
                let position = self.push(Op::Input(Input::WorldPosition), 3);
                let scale = a(self, "Scale", memo)?;
                let v = self.push(
                    Op::WorldAligned {
                        texture,
                        position,
                        scale,
                    },
                    4,
                );
                rgba(self, v, pin)
            }
            "NormalMap" => {
                let sample = a(self, "Sample", memo)?;
                let strength = a(self, "Strength", memo)?;
                // As `material_surface` unpacks a normal map: X and Y from the texel, Z from the
                // unit length before X and Y are scaled (glTF scales X and Y only).
                let xy = self.swizzle(sample, &[0, 1]);
                let two = self.scalar(2.0);
                let one = self.scalar(1.0);
                let doubled = self.binary(Binary::Mul, xy, two);
                let unpacked = self.binary(Binary::Sub, doubled, one);
                let dot = self.binary(Binary::Dot, unpacked, unpacked);
                let rest = self.binary(Binary::Sub, one, dot);
                let zero = self.scalar(0.0);
                let clamped = self.binary(Binary::Max, rest, zero);
                let z = self.unary(Unary::Sqrt, clamped);
                let scaled = self.binary(Binary::Mul, unpacked, strength);
                self.push(Op::Compose(vec![scaled, z]), 3)
            }
            // Both read their parameters and take their texture's slot on either tier, so the
            // parameter block and the bindings are the same whichever tier draws the material.
            "ParallaxUV" => {
                let full = self.options.tier == Tier::Full;
                let uv = a(self, "UV", memo)?;
                let texture = self.texture_sampled(scope, node, full)?;
                let scale = a(self, "Scale", memo)?;
                if !full {
                    // No height map on this tier: the surface is as flat as its normal map.
                    uv
                } else {
                    self.push(Op::Parallax { texture, uv, scale }, 2)
                }
            }
            "DetailNormal" => {
                let full = self.options.tier == Tier::Full;
                let normal = a(self, "Normal", memo)?;
                let texture = self.texture_sampled(scope, node, full)?;
                let uv = a(self, "UV", memo)?;
                let scale = a(self, "Scale", memo)?;
                let strength = a(self, "Strength", memo)?;
                if !full {
                    normal
                } else {
                    self.push(
                        Op::DetailNormal {
                            texture,
                            normal,
                            uv,
                            scale,
                            strength,
                        },
                        3,
                    )
                }
            }
            "Scalar" => {
                let value = number(node, "value").unwrap_or(0.0) as f32;
                self.scalar(value)
            }
            "Vector" => {
                let literal = node.settings.get("value");
                let value = literal
                    .and_then(literal_floats)
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let v = self.constant(value, 4);
                rgba(self, v, pin)
            }
            "Add" | "Subtract" | "Multiply" | "Divide" | "Min" | "Max" | "Power" => {
                let (l, r) = match name {
                    "Power" => ("Base", "Exponent"),
                    _ => ("A", "B"),
                };
                let x = a(self, l, memo)?;
                let y = a(self, r, memo)?;
                let op = match name {
                    "Add" => Binary::Add,
                    "Subtract" => Binary::Sub,
                    "Multiply" => Binary::Mul,
                    "Divide" => Binary::Div,
                    "Min" => Binary::Min,
                    "Max" => Binary::Max,
                    _ => Binary::Pow,
                };
                self.binary(op, x, y)
            }
            "Lerp" => {
                let x = a(self, "A", memo)?;
                let y = a(self, "B", memo)?;
                let t = a(self, "Alpha", memo)?;
                let (w, v) = self.widest(&[x, y, t]);
                self.push(Op::Lerp(v[0], v[1], v[2]), w)
            }
            "Clamp" => {
                let x = a(self, "X", memo)?;
                let lo = a(self, "Min", memo)?;
                let hi = a(self, "Max", memo)?;
                let (w, v) = self.widest(&[x, lo, hi]);
                self.push(Op::Clamp(v[0], v[1], v[2]), w)
            }
            "SmoothStep" => {
                let lo = a(self, "Min", memo)?;
                let hi = a(self, "Max", memo)?;
                let x = a(self, "X", memo)?;
                let (w, v) = self.widest(&[lo, hi, x]);
                self.push(Op::SmoothStep(v[0], v[1], v[2]), w)
            }
            "Step" => {
                let edge = a(self, "Edge", memo)?;
                let x = a(self, "X", memo)?;
                self.binary(Binary::Step, edge, x)
            }
            "Saturate" | "OneMinus" | "Abs" | "Floor" | "Frac" | "Sqrt" | "Sin" | "Cos"
            | "Normalize" | "Length" => {
                let x = a(self, "X", memo)?;
                let op = match name {
                    "Saturate" => Unary::Saturate,
                    "OneMinus" => Unary::OneMinus,
                    "Abs" => Unary::Abs,
                    "Floor" => Unary::Floor,
                    "Frac" => Unary::Frac,
                    "Sqrt" => Unary::Sqrt,
                    "Sin" => Unary::Sin,
                    "Cos" => Unary::Cos,
                    "Normalize" => Unary::Normalize,
                    _ => Unary::Length,
                };
                if op == Unary::Sqrt {
                    // Below zero is taken as zero, as the node says.
                    let zero = self.scalar(0.0);
                    let clamped = self.binary(Binary::Max, x, zero);
                    self.unary(op, clamped)
                } else {
                    self.unary(op, x)
                }
            }
            "If" => {
                let x = a(self, "A", memo)?;
                let y = a(self, "B", memo)?;
                let g = a(self, "AGreater", memo)?;
                let o = a(self, "Otherwise", memo)?;
                let (w, v) = self.widest(&[g, o]);
                self.push(
                    Op::Select {
                        a: x,
                        b: y,
                        greater: v[0],
                        otherwise: v[1],
                    },
                    w,
                )
            }
            "Dot" | "Distance" | "Cross" => {
                let x = a(self, "A", memo)?;
                let y = a(self, "B", memo)?;
                let op = match name {
                    "Dot" => Binary::Dot,
                    "Distance" => Binary::Distance,
                    _ => Binary::Cross,
                };
                self.binary(op, x, y)
            }
            "Combine" => {
                let parts = ["R", "G", "B", "A"]
                    .iter()
                    .map(|p| a(self, p, memo))
                    .collect::<Result<Vec<_>, _>>()?;
                let width = match pin {
                    "RG" => 2,
                    "RGB" => 3,
                    _ => 4,
                };
                self.push(Op::Compose(parts[..width].to_vec()), width as u8)
            }
            "Split" => {
                let v = a(self, "In", memo)?;
                let lane = match pin {
                    "R" => 0,
                    "G" => 1,
                    "B" => 2,
                    _ => 3,
                };
                self.swizzle(v, &[lane])
            }
            "Noise" => {
                let position = a(self, "Position", memo)?;
                let scale = a(self, "Scale", memo)?;
                let octaves = number(node, "octaves").unwrap_or(1.0).clamp(1.0, 6.0) as u8;
                self.push(
                    Op::Noise {
                        position,
                        scale,
                        octaves,
                    },
                    1,
                )
            }
            "Panner" => {
                let uv = a(self, "UV", memo)?;
                let time = a(self, "Time", memo)?;
                let speed = a(self, "Speed", memo)?;
                let moved = self.binary(Binary::Mul, speed, time);
                self.binary(Binary::Add, uv, moved)
            }
            "Fresnel" => {
                let exponent = a(self, "Exponent", memo)?;
                let base = a(self, "BaseReflect", memo)?;
                let normal = a(self, "Normal", memo)?;
                let view = self.push(Op::Input(Input::ViewDirection), 3);
                let cos = self.binary(Binary::Dot, normal, view);
                let zero = self.scalar(0.0);
                let facing = self.binary(Binary::Max, cos, zero);
                let away = self.unary(Unary::OneMinus, facing);
                let away = self.binary(Binary::Max, away, zero);
                let rim = self.binary(Binary::Pow, away, exponent);
                let rest = self.unary(Unary::OneMinus, base);
                let lifted = self.binary(Binary::Mul, rest, rim);
                self.binary(Binary::Add, base, lifted)
            }
            "Preview" => a(self, "In", memo)?,
            "FunctionInput" => {
                let input = text(node, "name").unwrap_or_default();
                match scope.arguments.get(&input) {
                    Some(&r) => r,
                    None => a(self, "Preview", memo)?,
                }
            }
            "Function" => {
                let graph = text(node, "graph")
                    .filter(|g| !g.is_empty())
                    .ok_or_else(|| error(scope.at(node.id), "a function node names its graph"))?;
                let mut arguments = BTreeMap::new();
                for input in setting_names(&node.settings, "inputs") {
                    if scope.wire(node.id, &input).is_some() || node.pins.contains_key(&input) {
                        let r =
                            self.input(scope, node, &input, MaterialPin::Any, [0.0; 4], memo)?;
                        arguments.insert(input, r);
                    }
                }
                let outputs = self.function(scope, node.id, &graph, arguments)?;
                outputs.get(pin).copied().ok_or_else(|| {
                    error(
                        scope.at(node.id),
                        format!("`{graph}` has no Function Output named `{pin}`"),
                    )
                })?
            }
            "LayerBlend" => {
                let layers = setting_names(&node.settings, "layers");
                if layers.is_empty() || layers.len() > 4 {
                    return Err(error(
                        scope.at(node.id),
                        "a layer blend has one to four layers",
                    ));
                }
                let attribute = pin;
                let (width, default) = match attribute {
                    "BaseColor" => (3, [0.8, 0.8, 0.8, 0.0]),
                    "Normal" => (3, [0.0, 0.0, 1.0, 0.0]),
                    "Roughness" => (1, [0.5, 0.0, 0.0, 0.0]),
                    "Metallic" => (1, [0.0; 4]),
                    "Occlusion" => (1, [1.0, 0.0, 0.0, 0.0]),
                    _ => (3, [0.0; 4]),
                };
                let mut result: Option<Ref> = None;
                for (i, layer) in layers.iter().enumerate() {
                    let outputs = self.function(scope, node.id, layer, BTreeMap::new())?;
                    let value = match outputs.get(attribute) {
                        Some(&r) => self.coerce(r, width),
                        None => self.constant(default, width),
                    };
                    result = Some(match result {
                        None => value,
                        Some(under) => {
                            let mask = a(self, &format!("Mask{i}"), memo)?;
                            let mask = self.coerce(mask, 1);
                            let mask = self.coerce(mask, width);
                            let blended = self.push(Op::Lerp(under, value, mask), width);
                            if attribute == "Normal" {
                                self.unary(Unary::Normalize, blended)
                            } else {
                                blended
                            }
                        }
                    });
                }
                result.expect("at least one layer")
            }
            "Custom" => {
                let code = text(node, "code").unwrap_or_default();
                let inputs: Vec<(String, u8)> = setting_names(&node.settings, "inputs")
                    .iter()
                    .filter_map(|e| custom_input(e))
                    .map(|(n, w)| (n, w as u8))
                    .collect();
                let output = match text(node, "output").as_deref() {
                    Some("f32") => 1,
                    Some("vec2") => 2,
                    Some("vec3") => 3,
                    _ => 4,
                };
                let function = CustomFunction {
                    code,
                    inputs: inputs.clone(),
                    output,
                };
                crate::custom::validate(&function).map_err(|message| {
                    error(
                        scope.at(node.id),
                        format!("the custom WGSL does not compile: {message}"),
                    )
                })?;
                let index = match self.custom.iter().position(|c| *c == function) {
                    Some(index) => index,
                    None => {
                        if self.custom.len() == MAX_CUSTOM {
                            return Err(error(
                                scope.at(node.id),
                                format!("a graph has at most {MAX_CUSTOM} custom nodes"),
                            ));
                        }
                        self.custom.push(function);
                        self.custom.len() - 1
                    }
                };
                let mut args = Vec::new();
                for (input, width) in &inputs {
                    let r = self.input(scope, node, input, MaterialPin::Any, [0.0; 4], memo)?;
                    args.push(self.coerce(r, *width));
                }
                self.push(
                    Op::Custom {
                        index: index as u16,
                        args,
                    },
                    output,
                )
            }
            other => {
                return Err(error(
                    scope.at(node.id),
                    format!("`{other}` is an output node, not a value"),
                ));
            }
        })
    }

    /// Inlines a material function, answering its outputs by name.
    fn function(
        &mut self,
        scope: &Scope<'_>,
        id: NodeId,
        graph: &str,
        arguments: BTreeMap<String, Ref>,
    ) -> Result<BTreeMap<String, Ref>, CompileError> {
        if self.stack.iter().any(|g| g == graph) || graph == scope.file {
            return Err(error(
                scope.at(id),
                format!("`{graph}` places itself, through its functions"),
            ));
        }
        if self.stack.len() == MAX_FUNCTION_DEPTH {
            return Err(error(
                scope.at(id),
                format!("material functions nest at most {MAX_FUNCTION_DEPTH} deep"),
            ));
        }
        let asset = (self.options.loader)(graph)
            .map_err(|e| error(scope.at(id), format!("cannot load `{graph}`: {e}")))?;
        if !asset.is_material() {
            return Err(error(
                scope.at(id),
                format!("`{graph}` is not a material graph"),
            ));
        }
        let [body] = asset.event_graphs.as_slice() else {
            return Err(error(
                scope.at(id),
                format!("`{graph}` has one graph of values"),
            ));
        };
        let inner = Scope::new(graph.to_owned(), body, arguments)?;
        self.stack.push(graph.to_owned());
        let mut memo = HashMap::new();
        let mut outputs = BTreeMap::new();
        let mut nodes: Vec<&Node> = body
            .nodes
            .iter()
            .filter(|n| n.key == "material.FunctionOutput")
            .collect();
        nodes.sort_by_key(|n| n.id);
        for node in nodes {
            let name = text(node, "name").unwrap_or_else(|| "Out".to_owned());
            let value = self.input(&inner, node, "In", MaterialPin::Any, [0.0; 4], &mut memo)?;
            outputs.insert(name, value);
        }
        self.stack.pop();
        Ok(outputs)
    }
}

/// The input a pin reads when nothing is wired to it and no value is set on it.
fn default_input(key: &str, pin: &str) -> Option<Input> {
    match (key, pin) {
        (
            "material.TextureSample"
            | "material.ParallaxUV"
            | "material.DetailNormal"
            | "material.Panner",
            "UV",
        ) => Some(Input::TexCoord0),
        ("material.Noise", "Position") => Some(Input::WorldPosition),
        ("material.Panner", "Time") => Some(Input::Time),
        ("material.Fresnel", "Normal") => Some(Input::VertexNormal),
        _ => None,
    }
}

fn name_is(node: &Node, name: &str) -> bool {
    node.key.strip_prefix("material.") == Some(name)
}

//! Material graphs in the engine (Phase 74, ADR 0117).
//!
//! A scene's material whose `parent` names a material graph (`*.matgraph.ron`), or another
//! material file that ends in one, is a graph material: the instance chain is resolved
//! (`ackee_material::resolve_instance`), the graph compiled for both tiers with the instance's
//! static switches, registered with the renderer -- which builds every pipeline it draws with
//! there and then, as the scene loads -- and the instance's parameters and textures become the
//! material's parameter block and slots. Instances of one graph with the same switches share
//! its pipelines.
//!
//! `ACKEE_MATERIALS_AS_GRAPHS=1` (or [`set_templates_as_graphs`]) draws every template material
//! that converts through its graph instead (`ackee_material::template`): the check that a
//! project's templates expressed as graphs render what the templates render.
//!
//! The game's time a graph's Time node reads is the fixed-step clock ([`feed_material_time`]).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_ecs::World;
use ackee_material::template::{TemplateKind, TemplateMaterial, template_graph};
use ackee_material::{Blend, CompileOptions, CompiledMaterial, ParameterBlock, Tier as GraphTier};
use ackee_render::{
    GRAPH_GLOBALS, GraphMaterial, GraphShader, MaterialDesc, MaterialTemplate, MaterialTexture,
    Renderer,
};
use ackee_scene::format::MaterialDesc as SceneMaterial;

/// A graph compiled for both tiers.
#[derive(Debug)]
pub struct CompiledGraph {
    pub full: CompiledMaterial,
    /// `None` where the graph does not build on the Downlevel tier, with why in the log.
    pub downlevel: Option<CompiledMaterial>,
}

impl CompiledGraph {
    /// How the graph blends, as the renderer's templates name it.
    pub fn template(&self) -> MaterialTemplate {
        let settings = &self.full.program.settings;
        match settings.blend {
            Blend::Masked => MaterialTemplate::Masked,
            Blend::Translucent => MaterialTemplate::Transparent,
            Blend::Opaque if settings.unlit => MaterialTemplate::Unlit,
            Blend::Opaque => MaterialTemplate::Lit,
        }
    }

    /// What the renderer builds the graph's pipelines from.
    pub fn shader(&self, name: &str) -> GraphShader {
        GraphShader {
            name: name.to_owned(),
            full: self.full.wgsl.clone(),
            downlevel: self.downlevel.as_ref().map(|d| d.wgsl.clone()),
            template: self.template(),
        }
    }
}

/// Compiles a graph for both tiers.
pub fn compile_graph(
    asset: &ackee_graph::GraphAsset,
    switches: &BTreeMap<String, bool>,
    loader: &dyn Fn(&str) -> Result<ackee_graph::GraphAsset, String>,
) -> Result<CompiledGraph, String> {
    let options = |tier| CompileOptions {
        tier,
        switches,
        loader,
    };
    let full = ackee_material::compile_material(asset, options(GraphTier::Full))
        .map_err(|e| e.to_string())?;
    let downlevel = match ackee_material::compile_material(asset, options(GraphTier::Downlevel)) {
        Ok(compiled) => Some(compiled),
        Err(error) => {
            ackee_core::log::warn!(%error, "a material graph does not build on the Downlevel tier");
            None
        }
    };
    Ok(CompiledGraph { full, downlevel })
}

/// A compiled graph's key: its file, its text's hash and the switches it was compiled with.
type GraphKey = (PathBuf, u64, Vec<(String, bool)>);

/// The compiled graphs of a scene's materials, shared between instances.
#[derive(Debug, Default)]
pub struct GraphCache {
    /// By graph file, its text's hash and the switches.
    compiled: HashMap<GraphKey, Result<Arc<CompiledGraph>, String>>,
    /// The graphs registered with the renderer, by their pipeline key.
    registered: HashMap<u64, ackee_render::GraphId>,
    /// Each registered graph's parameters, in block order (Phase 74c): what names a
    /// material's block, for the parameters gameplay sets on one entity.
    layouts: HashMap<ackee_render::GraphId, Vec<ackee_material::program::Parameter>>,
    /// Whether the budget warning has been given.
    warned: bool,
}

fn text_hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Loads a material graph from the asset root.
pub fn load_graph(asset_root: &Path, path: &str) -> Result<ackee_graph::GraphAsset, String> {
    ackee_graph::GraphAsset::load(&asset_root.join(path)).map_err(|e| e.to_string())
}

impl GraphCache {
    /// A registered graph's parameters, in the order of its materials' blocks.
    pub fn layout(
        &self,
        id: ackee_render::GraphId,
    ) -> Option<&[ackee_material::program::Parameter]> {
        self.layouts.get(&id).map(Vec::as_slice)
    }

    /// A graph compiled with `switches`, from the cache where its text is unchanged.
    pub fn compiled(
        &mut self,
        asset_root: &Path,
        graph: &str,
        switches: &BTreeMap<String, bool>,
    ) -> Result<Arc<CompiledGraph>, String> {
        let path = asset_root.join(graph);
        let text = ackee_vfs::read_to_string(&path).map_err(|e| format!("`{graph}`: {e}"))?;
        let key = (
            path.clone(),
            text_hash(&text),
            switches.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        );
        if let Some(found) = self.compiled.get(&key) {
            return found.clone();
        }
        let compiled = ackee_graph::GraphAsset::parse(&text, &path)
            .map_err(|e| e.to_string())
            .and_then(|asset| {
                compile_graph(&asset, switches, &|p| load_graph(asset_root, p))
                    .map_err(|e| format!("`{graph}`: {e}"))
            })
            .map(Arc::new);
        self.compiled.insert(key, compiled.clone());
        compiled
    }

    /// Registers a compiled graph with the renderer, once.
    pub fn register(
        &mut self,
        renderer: &mut Renderer,
        name: &str,
        compiled: &CompiledGraph,
    ) -> Result<ackee_render::GraphId, String> {
        let key = ackee_material::pipeline_key(&compiled.full);
        if let Some(&id) = self.registered.get(&key) {
            return Ok(id);
        }
        let id = renderer.register_material_graph(compiled.shader(name))?;
        self.registered.insert(key, id);
        self.layouts
            .insert(id, compiled.full.program.parameters.clone());
        let count = renderer.material_graph_count();
        let (pipelines, seconds) = renderer.material_graph_pipelines();
        ackee_core::log::info!(
            graph = name,
            graphs = count,
            pipelines,
            ms = seconds * 1000.0,
            "material graph built"
        );
        if count > ackee_material::GRAPH_MATERIAL_BUDGET && !self.warned {
            self.warned = true;
            ackee_core::log::warn!(
                graphs = count,
                budget = ackee_material::GRAPH_MATERIAL_BUDGET,
                "more graph materials than the budget: each is a set of pipelines built at start"
            );
        }
        Ok(id)
    }
}

/// A graph material before its textures are loaded: the renderer's material, and the files its
/// slots take (slot, file relative to the asset root, sRGB).
#[derive(Debug, Clone)]
pub struct GraphPlan {
    pub desc: MaterialDesc,
    pub textures: Vec<(usize, String, bool)>,
    /// The graph file, for hot reload to watch.
    pub graph: String,
}

impl GraphPlan {
    /// Puts a loaded texture in its slot.
    pub fn set_texture(&mut self, slot: usize, texture: Option<MaterialTexture>) {
        let d = &mut self.desc;
        let field = match slot {
            0 => &mut d.base_color_texture,
            1 => &mut d.normal_texture,
            2 => &mut d.metallic_roughness_texture,
            3 => &mut d.occlusion_texture,
            4 => &mut d.emissive_texture,
            5 => &mut d.clearcoat_texture,
            6 => &mut d.sheen_texture,
            7 => &mut d.layer_texture,
            8 => &mut d.height_texture,
            _ => &mut d.detail_normal_texture,
        };
        *field = texture;
    }
}

/// The renderer's material for a scene material that is an instance of a graph, or `None` for
/// a template material. A graph that does not compile or build is logged and drawn as the
/// template the material otherwise says.
pub fn graph_material(
    cache: &mut GraphCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    material: &SceneMaterial,
) -> Option<GraphPlan> {
    material.parent.as_ref()?;
    let instance = match ackee_material::resolve_instance(material, &|p| {
        SceneMaterial::load(&asset_root.join(p)).map_err(|e| e.to_string())
    }) {
        Ok(Some(instance)) => instance,
        Ok(None) => return None,
        Err(error) => {
            ackee_core::log::error!(%error, "a material instance does not resolve");
            return None;
        }
    };
    let switches = instance.switches();
    let compiled = match cache.compiled(asset_root, &instance.graph, &switches) {
        Ok(compiled) => compiled,
        Err(error) => {
            ackee_core::log::error!(%error, "a material graph does not compile");
            return None;
        }
    };
    let id = match cache.register(renderer, &instance.graph, &compiled) {
        Ok(id) => id,
        Err(error) => {
            ackee_core::log::error!(%error, "a material graph cannot be drawn");
            return None;
        }
    };
    let program = &compiled.full.program;
    let block = ParameterBlock::new(program, &instance.parameters);
    for warning in &block.warnings {
        ackee_core::log::warn!(graph = instance.graph.as_str(), "{warning}");
    }
    Some(GraphPlan {
        desc: desc_for(renderer, &compiled, id, &block, material),
        textures: texture_files(&block),
        graph: instance.graph.clone(),
    })
}

/// A graph material's renderer material: the graph, its block and slots, and the scene
/// material's flags.
fn desc_for(
    renderer: &mut Renderer,
    compiled: &CompiledGraph,
    id: ackee_render::GraphId,
    block: &ParameterBlock,
    material: &SceneMaterial,
) -> MaterialDesc {
    let program = &compiled.full.program;
    let mut globals = [None; GRAPH_GLOBALS];
    for (slot, name) in globals.iter_mut().zip(&block.globals) {
        *slot = renderer.material_parameter_slot(name);
    }
    let clear_coat = program.is_wired("ClearCoat") || program.is_wired("ClearCoatRoughness");
    let anisotropy = program.is_wired("Anisotropy");
    let mut extensions = ackee_asset::MaterialExtensions::default();
    if anisotropy {
        // The layered shading multiplies the graph's anisotropy by this factor.
        extensions.anisotropy = 1.0;
    }
    MaterialDesc {
        template: compiled.template(),
        alpha_cutoff: program.settings.alpha_cutoff,
        double_sided: program.settings.two_sided || material.double_sided,
        cast_shadows: material.cast_shadows.unwrap_or(true),
        sway: material.sway,
        view_model: material.view_model,
        weather: material.weather,
        porosity: material.porosity,
        toon: material.toon.unwrap_or(true),
        // What lighting reads from the uniform multiplies the graph's values: one.
        base_color: [1.0; 4],
        emissive: [1.0; 3],
        occlusion_strength: 1.0,
        extensions,
        graph: Some(GraphMaterial {
            id,
            parameters: block.values,
            globals,
            clear_coat,
            anisotropy,
        }),
        ..Default::default()
    }
}

/// [`set_templates_as_graphs`]: 0 for the setting's say, 1 off, 2 on.
static AS_GRAPHS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Draws template materials through their graphs from the next material built (`Some(true)`),
/// never (`Some(false)`), or as `ACKEE_MATERIALS_AS_GRAPHS` says
/// (`None`): for a test that compares the two in one process.
pub fn set_templates_as_graphs(on: Option<bool>) {
    let value = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    AS_GRAPHS.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Whether template materials are drawn through their graphs (`ACKEE_MATERIALS_AS_GRAPHS`).
pub fn templates_as_graphs() -> bool {
    match AS_GRAPHS.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => std::env::var("ACKEE_MATERIALS_AS_GRAPHS").is_ok_and(|v| v == "1"),
    }
}

/// A template material as its graph's recipe reads it, with the clamps the renderer's uniform
/// gives the factors.
pub fn template_of(desc: &MaterialDesc) -> TemplateMaterial {
    let maps = [
        desc.base_color_texture,
        desc.normal_texture,
        desc.metallic_roughness_texture,
        desc.occlusion_texture,
        desc.emissive_texture,
        desc.clearcoat_texture,
        desc.sheen_texture,
        desc.layer_texture,
        desc.height_texture,
        desc.detail_normal_texture,
    ]
    .map(|m| m.is_some());
    TemplateMaterial {
        kind: match (desc.template, desc.surface_kind) {
            (_, kind) if kind != ackee_render::SurfaceKind::Standard => TemplateKind::Face,
            (MaterialTemplate::Unlit, _) => TemplateKind::Unlit,
            (MaterialTemplate::Masked, _) => TemplateKind::Masked,
            (MaterialTemplate::Transparent, _) => TemplateKind::Transparent,
            _ => TemplateKind::Lit,
        },
        maps,
        base_color: desc.base_color,
        metallic: desc.metallic.clamp(0.0, 1.0),
        roughness: desc.roughness.clamp(0.04, 1.0),
        normal_scale: desc.normal_scale,
        height_scale: desc.height_scale.max(0.0),
        detail_scale: desc.detail_scale.max(1e-3),
        detail_strength: desc.detail_strength.clamp(0.0, 1.0),
        alpha_cutoff: desc.alpha_cutoff,
        double_sided: desc.double_sided,
        base_color_parameter: desc
            .base_color_parameter
            .map(|_| BASE_COLOR_GLOBAL.to_owned()),
        roughness_parameter: desc
            .roughness_parameter
            .map(|_| ROUGHNESS_GLOBAL.to_owned()),
        layered: desc.extensions != ackee_asset::MaterialExtensions::default()
            || !desc.texture_transform.is_identity()
            || desc.subsurface.is_some(),
    }
}

/// The names a converted template's global parameters carry: the template names slots, not
/// names, so the converted material hands the graph the template's slots by these.
const BASE_COLOR_GLOBAL: &str = "__template_base_color";
const ROUGHNESS_GLOBAL: &str = "__template_roughness";

/// A template material drawn through its graph: the template's own uniform (whose occlusion
/// strength, emissive factor and index of refraction lighting reads as it reads a template's)
/// with the graph's recipe in place of the template's. `None` where the template stays one.
pub fn template_as_graph(
    cache: &mut GraphCache,
    renderer: &mut Renderer,
    desc: &MaterialDesc,
) -> Option<MaterialDesc> {
    let template = template_of(desc);
    let asset = template_graph(&template).ok()?;
    let compiled = match compile_graph(&asset, &BTreeMap::new(), &|p| {
        Err(format!("a template's graph places no function (`{p}`)"))
    }) {
        Ok(compiled) => Arc::new(compiled),
        Err(error) => {
            ackee_core::log::error!(%error, "a template's graph does not compile");
            return None;
        }
    };
    let id = match cache.register(renderer, "template", &compiled) {
        Ok(id) => id,
        Err(error) => {
            ackee_core::log::error!(%error, "a template's graph cannot be drawn");
            return None;
        }
    };
    let program = &compiled.full.program;
    let block = ParameterBlock::new(program, &BTreeMap::new());
    let mut globals = [None; GRAPH_GLOBALS];
    for (slot, name) in globals.iter_mut().zip(&program.globals) {
        *slot = match name.as_str() {
            BASE_COLOR_GLOBAL => desc.base_color_parameter,
            ROUGHNESS_GLOBAL => desc.roughness_parameter,
            _ => None,
        };
    }
    Some(MaterialDesc {
        graph: Some(GraphMaterial {
            id,
            parameters: block.values,
            globals,
            clear_coat: false,
            anisotropy: false,
        }),
        ..*desc
    })
}

/// Hands the renderer the game's time for the graphs' Time node: the fixed-step clock's.
pub fn feed_material_time(world: &mut World) {
    let seconds = world
        .resource::<ackee_core::time::Time>()
        .map_or(0.0, |time| time.elapsed_secs());
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_material_time(seconds);
    }
}

/// The compiled graph's texture parameters' files by slot, for a tool that loads them itself.
pub fn texture_files(block: &ParameterBlock) -> Vec<(usize, String, bool)> {
    block
        .textures
        .iter()
        .enumerate()
        .filter_map(|(slot, t)| t.as_ref().map(|(f, s)| (slot, f.clone(), *s)))
        .collect()
}

/// A post-process material graph as a 63c post effect's source (74d): its parameters read the
/// effect's, by name (`names` is the `*.post.ron`'s list, in `params.values` order); one the
/// effect does not list reads the graph's default.
pub fn post_effect(asset_root: &Path, graph: &str, names: &[&str]) -> Result<String, String> {
    let asset = load_graph(asset_root, graph)?;
    // The Full tier's rules: a post effect's Scene Color is its picture, which both tiers have.
    let program = ackee_material::compile(
        &asset,
        CompileOptions {
            tier: GraphTier::Full,
            switches: &BTreeMap::new(),
            loader: &|p| load_graph(asset_root, p),
        },
    )
    .map_err(|e| format!("`{graph}`: {e}"))?;
    let slots: Vec<Option<usize>> = program
        .parameters
        .iter()
        .map(|p| names.iter().position(|n| *n == p.name))
        .collect();
    ackee_material::domains::post_effect_source(&program, &slots)
        .map_err(|e| format!("`{graph}`: {e}"))
}

//! Graph materials (Phase 74, ADR 0117): materials whose surface is a material graph's
//! generated WGSL rather than a template's fixed recipe.
//!
//! The renderer does not compile graphs (that is `ackee_material`'s). It is handed a graph's
//! generated code for each tier ([`GraphShader`]), builds the shaders that draw it -- the
//! forward pass's, the G-buffer pass's, the pre-pass's, and a masked graph's shadow -- with
//! `MATERIAL_GRAPH` defined and the code as `generated/material_graph.wgsl`, and builds their
//! pipelines when it is registered: every graph a project uses is known when it is cooked, so
//! nothing is built while frames are drawn. A template material's shaders never see any of it.
//!
//! A graph material is otherwise a material like any other: the same bind group, its textures
//! in the template's slots and its parameter block after the template's uniform
//! ([`GraphMaterial`]). Its draws take the vertex path (as a swaying material's do), since the
//! GPU-driven meshlet path shades with the templates' shaders. Virtual geometry draws a graph
//! material through the graph (Phase 86a): its resolve, its pre-pass, and a masked graph's
//! raster and cascade, built here beside the rest.

use std::borrow::Cow;
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use super::{
    DEPTH_FORMAT, MaterialTemplate, PipelineKey, RenderFrame, Renderer, SKIN_ATTRIBUTES,
    SkinVertex, Tier, VERTEX_ATTRIBUTES, Vertex, forward_depth, forward_entry, shader_defines,
    with_defines,
};

/// A graph material's parameter block: one value per scalar or vector parameter.
pub const GRAPH_PARAMETERS: usize = 32;
/// The most global material parameters one graph reads.
pub const GRAPH_GLOBALS: usize = 8;
/// The name the generated code is included by.
const GENERATED: &str = "generated/material_graph.wgsl";
/// [`super::Draw::shadow_mode`] for a masked graph material: its own shadow pipeline.
pub(super) const GRAPH_SHADOW_MODE: u8 = 3;

/// A registered material graph's shaders and pipelines, by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GraphId(pub(crate) u16);

impl GraphId {
    /// The number the pipeline keys carry (zero is a template material).
    pub fn index(self) -> u16 {
        self.0
    }
}

/// A material graph as the renderer builds it: its generated WGSL for each tier, and how it
/// blends ([`MaterialTemplate::Lit`], `Unlit`, `Masked` or `Transparent`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphShader {
    /// For logs and the frame debugger.
    pub name: String,
    /// `ackee_material`'s library and the graph's generated functions, compiled for the Full
    /// tier.
    pub full: String,
    /// The same for the Downlevel tier, where the graph builds there.
    pub downlevel: Option<String>,
    pub template: MaterialTemplate,
}

/// What a material is when it is a graph material ([`super::MaterialDesc::graph`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphMaterial {
    pub id: GraphId,
    /// The parameter block (`ackee_material::ParameterBlock::values`).
    pub parameters: [[f32; 4]; GRAPH_PARAMETERS],
    /// The global parameters the graph reads, as slots ([`Renderer::material_parameter_slot`]).
    pub globals: [Option<u32>; GRAPH_GLOBALS],
    /// Whether the graph wires its clear coat, or its anisotropy: the layered shading runs for
    /// those, with the graph's values in it.
    pub clear_coat: bool,
    pub anisotropy: bool,
}

/// What a graph material's uniform carries after the template's (`Material::graph` and
/// `graph_globals` in common/material.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GraphUniform {
    graph: [[f32; 4]; GRAPH_PARAMETERS],
    globals: [[u32; 4]; 2],
}

impl GraphMaterial {
    pub(super) fn uniform(&self) -> GraphUniform {
        let mut globals = [[0u32; 4]; 2];
        for (i, slot) in self.globals.iter().enumerate() {
            globals[i / 4][i % 4] = crate::parameters::slot_code(*slot);
        }
        GraphUniform {
            graph: self.parameters,
            globals,
        }
    }
}

/// What the frame half keeps of the graphs: their shaders, and the pipelines that are not in
/// the scene's own maps. The forward pass's go into `ScenePipelines::forward` and
/// `forward_reuse` under keys carrying the graph, and the G-buffer pass's into the deferred
/// pipeline's, so the passes look them up as they look up a template's.
#[derive(Default)]
pub(super) struct GraphPipelines {
    /// By [`GraphId`] minus one.
    pub shaders: Vec<GraphShader>,
    /// A masked graph's shadow pipelines, by `(graph, skinned)`.
    pub shadows: HashMap<(u16, bool), wgpu::RenderPipeline>,
    /// The pre-pass's, by `(graph, path)`.
    pub motion: HashMap<(u16, u8), wgpu::RenderPipeline>,
    /// Virtual geometry's, by graph (Phase 86a), where the device draws virtual geometry.
    pub virtual_geometry: HashMap<u16, crate::virtual_raster::VirtualGraphPipelines>,
    /// How many pipelines the graphs have built, all told.
    pub built: usize,
    /// How long building them took, in seconds.
    pub seconds: f64,
}

impl std::fmt::Debug for GraphPipelines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphPipelines")
            .field("graphs", &self.shaders.len())
            .field("built", &self.built)
            .finish_non_exhaustive()
    }
}

/// One pipeline of a graph's set, so the set can be built on the worker pool.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GraphJob {
    /// A forward pipeline, and whether it is the depth-reuse permutation.
    Forward(PipelineKey, bool),
    Motion(crate::screen_space::MotionPath),
    /// A masked graph's shadow, and whether skinned.
    Shadow(bool),
}

/// The pre-pass paths a graph draws by: a graph's draws never morph in the vertex shader.
const GRAPH_MOTION_PATHS: [crate::screen_space::MotionPath; 3] = [
    crate::screen_space::MotionPath::Static,
    crate::screen_space::MotionPath::Skinned,
    crate::screen_space::MotionPath::Posed,
];

/// The keys a graph's forward pipelines are built under.
fn forward_keys(graph: u16, template: MaterialTemplate) -> Vec<PipelineKey> {
    let mut keys = Vec::new();
    for skinned in [false, true] {
        for double_sided in [false, true] {
            // And each again for a draw whose model matrix mirrors the mesh.
            for mirrored in [false, true] {
                keys.push(PipelineKey {
                    template,
                    skinned,
                    double_sided,
                    morphing: false,
                    graph,
                    mirrored,
                });
            }
        }
    }
    keys
}

impl RenderFrame {
    /// The generated code for this frame half's tier.
    fn graph_source(&self, index: usize) -> Result<&str, String> {
        let shader = &self.material_graphs.shaders[index];
        match self.caps.tier {
            Tier::Full => Ok(&shader.full),
            Tier::Downlevel => shader.downlevel.as_deref().ok_or_else(|| {
                format!(
                    "the material graph `{}` does not build on the Downlevel tier",
                    shader.name
                )
            }),
        }
    }

    /// Builds every pipeline graph `index` draws with on this tier.
    ///
    /// The modules are made first, inside a validation scope, so a graph whose code does not
    /// build is an error here and not a panic; the pipelines are then built on the worker pool,
    /// as the scene's are at start (Phase 33b).
    pub(super) fn build_graph_pipelines(&mut self, index: usize) -> Result<(), String> {
        let started = std::time::Instant::now();
        let graph = index as u16 + 1;
        let template = self.material_graphs.shaders[index].template;
        let name = self.material_graphs.shaders[index].name.clone();
        let generated = self.graph_source(index)?.to_owned();
        let files = [(GENERATED, generated.as_str())];
        let defines = shader_defines(&self.caps);
        let graph_defines = with_defines(&defines, &["MATERIAL_GRAPH"]);
        let early_feedback = defines.contains(&"EARLY_FEEDBACK");
        let build = |file: &str| {
            self.shader_sources
                .build_with(file, &graph_defines, &files)
                .map_err(|e| format!("material graph `{name}`: {e}"))
        };
        let masked = template == MaterialTemplate::Masked;
        let forward_source = build("forward.wgsl")?;
        let motion_source = match template {
            MaterialTemplate::Transparent => None,
            _ => Some(build("motion.wgsl")?),
        };
        let shadow_source = match masked {
            true => Some(build("shadow.wgsl")?),
            false => None,
        };
        let device = &self.device;
        let modules = {
            let _serial = super::SerialPipelines::begin();
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = |label: &str, source: &str| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(Cow::Owned(source.to_owned())),
                })
            };
            let modules = (
                module("ackee material graph forward shader", &forward_source),
                motion_source
                    .as_deref()
                    .map(|source| module("ackee material graph motion shader", source)),
                shadow_source
                    .as_deref()
                    .map(|source| module("ackee material graph shadow shader", source)),
            );
            if let Some(error) = pollster::block_on(scope.pop()) {
                return Err(format!("material graph `{name}` does not build: {error}"));
            }
            modules
        };
        let (forward, motion_module, shadow_module) = &modules;
        let cache = self.pipeline_cache.as_ref().map(|file| &file.cache);
        let full = self.caps.tier == Tier::Full;
        let frame_layout = match (&self.frame_layout_full, full) {
            (Some(layout), true) => layout,
            _ => &self.frame_layout_downlevel,
        };
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee material graph layout"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let static_layout = layout(&[
            Some(frame_layout),
            Some(&self.material_layout),
            Some(self.object_layout()),
        ]);
        let skinned_layout = layout(&[
            Some(frame_layout),
            Some(&self.material_layout),
            Some(self.object_layout()),
            Some(&self.skin_layout),
        ]);
        let shadow_layouts = [false, true].map(|skinned| {
            layout(&[
                Some(&self.shadow_light_layout),
                Some(&self.material_layout),
                Some(self.object_layout()),
                skinned.then_some(&self.skin_layout),
            ])
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &VERTEX_ATTRIBUTES,
        };
        let skin_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<SkinVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &SKIN_ATTRIBUTES,
        };
        let masked_attributes = [
            VERTEX_ATTRIBUTES[0],
            VERTEX_ATTRIBUTES[2],
            VERTEX_ATTRIBUTES[4],
        ];
        // What to build: the forward pass's four and their two depth-reuse permutations, the
        // pre-pass's for the three paths a graph draws by (never a morphing one), and a masked
        // graph's two shadows.
        let mut jobs = Vec::new();
        for key in forward_keys(graph, template) {
            jobs.push(GraphJob::Forward(key, false));
        }
        for key in forward_keys(graph, template) {
            if let Some(reused) = key.reuse_key()
                && !jobs.contains(&GraphJob::Forward(reused, true))
            {
                jobs.push(GraphJob::Forward(reused, true));
            }
        }
        if motion_module.is_some() {
            for path in GRAPH_MOTION_PATHS {
                jobs.push(GraphJob::Motion(path));
            }
        }
        if shadow_module.is_some() {
            jobs.push(GraphJob::Shadow(false));
            jobs.push(GraphJob::Shadow(true));
        }
        let screen_space = &self.screen_space;
        let material_layout = &self.material_layout;
        let pipelines = super::build_in_order(&jobs, |job| match job {
            GraphJob::Forward(key, reuse) => {
                let transparent = key.template == MaterialTemplate::Transparent;
                let (layout, vertex_entry, buffers): (
                    _,
                    _,
                    Vec<Option<wgpu::VertexBufferLayout<'_>>>,
                ) = match key.skinned {
                    true => (
                        &skinned_layout,
                        "vs_skinned",
                        vec![
                            Some(vertex_layout.clone()),
                            Some(skin_vertex_layout.clone()),
                        ],
                    ),
                    false => (&static_layout, "vs_main", vec![Some(vertex_layout.clone())]),
                };
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ackee material graph forward pipeline"),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module: forward,
                        entry_point: Some(vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &buffers,
                    },
                    primitive: wgpu::PrimitiveState {
                        front_face: super::front_face(key.mirrored),
                        cull_mode: (!key.double_sided && !reuse).then_some(wgpu::Face::Back),
                        ..Default::default()
                    },
                    depth_stencil: Some(forward_depth(!transparent, reuse)),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: forward,
                        entry_point: Some(forward_entry(key.template, reuse && early_feedback)),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: crate::post::HDR_FORMAT,
                            blend: Some(if transparent {
                                wgpu::BlendState::ALPHA_BLENDING
                            } else {
                                wgpu::BlendState::REPLACE
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache,
                })
            }
            GraphJob::Motion(path) => screen_space.graph_motion_pipeline(
                device,
                motion_module.as_ref().expect("asked for above"),
                material_layout,
                cache,
                masked,
                path,
            ),
            GraphJob::Shadow(skinned) => {
                let module = shadow_module.as_ref().expect("asked for above");
                let buffers = [
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &masked_attributes,
                    }),
                    Some(skin_vertex_layout.clone()),
                ];
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ackee material graph shadow pipeline"),
                    layout: Some(&shadow_layouts[usize::from(skinned)]),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some(match skinned {
                            true => "vs_shadow_masked_skinned",
                            false => "vs_shadow_masked",
                        }),
                        compilation_options: Default::default(),
                        buffers: &buffers[..1 + usize::from(skinned)],
                    },
                    primitive: wgpu::PrimitiveState {
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Less),
                        stencil: Default::default(),
                        bias: wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_shadow_masked"),
                        compilation_options: Default::default(),
                        targets: &[],
                    }),
                    multiview_mask: None,
                    cache,
                })
            }
        });
        let built = pipelines.len();
        for (job, pipeline) in jobs.into_iter().zip(pipelines) {
            match job {
                GraphJob::Forward(key, false) => {
                    self.scene.forward.insert(key, pipeline);
                }
                GraphJob::Forward(key, true) => {
                    self.scene.forward_reuse.insert(key, pipeline);
                }
                GraphJob::Motion(path) => {
                    self.material_graphs
                        .motion
                        .insert((graph, path as u8), pipeline);
                }
                GraphJob::Shadow(skinned) => {
                    self.material_graphs
                        .shadows
                        .insert((graph, skinned), pipeline);
                }
            }
        }
        self.material_graphs.built += built;
        let virtual_geometry = self.build_graph_virtual(index)?;
        self.material_graphs.built += virtual_geometry;
        let gbuffer = self.build_graph_gbuffer(index)?;
        self.material_graphs.built += gbuffer;
        self.material_graphs.seconds += started.elapsed().as_secs_f64();
        Ok(())
    }

    /// The G-buffer pipelines of graph `index`, where the deferred pipeline has been built (it
    /// is built the first frame that asks for it, and builds the graphs' then). Answers how
    /// many it built.
    pub(super) fn build_graph_gbuffer(&mut self, index: usize) -> Result<usize, String> {
        let template = self.material_graphs.shaders[index].template;
        if self.deferred_gpu.is_none() || template == MaterialTemplate::Transparent {
            return Ok(0);
        }
        let Some(frame_layout) = self.frame_layout_full.as_ref() else {
            return Ok(0);
        };
        let graph = index as u16 + 1;
        let generated = self.graph_source(index)?.to_owned();
        let files = [(GENERATED, generated.as_str())];
        let defines = shader_defines(&self.caps);
        let source = self
            .shader_sources
            .build_with(
                "forward.wgsl",
                &with_defines(&defines, &["DEFERRED", "MATERIAL_GRAPH"]),
                &files,
            )
            .map_err(|e| e.to_string())?;
        let early_feedback = defines.contains(&"EARLY_FEEDBACK");
        let _serial = super::SerialPipelines::begin();
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ackee material graph g-buffer shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
            });
        let cache = self.pipeline_cache.as_ref().map(|file| &file.cache);
        let layouts = super::deferred::DeferredLayouts {
            frame: frame_layout,
            material: &self.material_layout,
            object: self.object_layout(),
            skin: &self.skin_layout,
            meshlet: None,
        };
        let mut pipelines = Vec::new();
        for (skinned, mirrored) in [(false, false), (false, true), (true, false), (true, true)] {
            let key = PipelineKey {
                template,
                skinned,
                double_sided: true,
                morphing: false,
                graph,
                mirrored,
            };
            pipelines.push((
                key,
                super::deferred::gbuffer_pipeline(
                    &self.device,
                    cache,
                    &module,
                    &layouts,
                    key,
                    early_feedback,
                ),
            ));
        }
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(format!(
                "a material graph's G-buffer pass cannot be built: {error}"
            ));
        }
        let built = pipelines.len();
        let gpu = self.deferred_gpu.as_mut().expect("checked above");
        for (key, pipeline) in pipelines {
            gpu.insert_gbuffer(key, pipeline);
        }
        Ok(built)
    }

    /// The virtual geometry pipelines of graph `index` (Phase 86a), where the device draws
    /// virtual geometry: the resolve and the pre-pass, and a masked graph's raster and cascade.
    /// Answers how many it built.
    pub(super) fn build_graph_virtual(&mut self, index: usize) -> Result<usize, String> {
        let template = self.material_graphs.shaders[index].template;
        if template == MaterialTemplate::Transparent {
            return Ok(0);
        }
        // The rasterer outlives a switch to the Downlevel tier, whose shaders it cannot take.
        let Some(rasterer) = self
            .virtual_rasterer
            .as_ref()
            .filter(|_| self.caps.gpu_driven)
        else {
            return Ok(0);
        };
        let graph = index as u16 + 1;
        let name = self.material_graphs.shaders[index].name.clone();
        let generated = self.graph_source(index)?.to_owned();
        let files = [(GENERATED, generated.as_str())];
        let defines = shader_defines(&self.caps);
        let build = |extra: &[&'static str]| {
            self.shader_sources
                .build_with(
                    "virtual_raster.wgsl",
                    &with_defines(&defines, extra),
                    &files,
                )
                .map_err(|e| format!("material graph `{name}`: {e}"))
        };
        // The resolve reads the frame as the forward pass does; the pre-pass and a masked
        // graph's raster and cascade bind none, so their copy is built as a depth pass is.
        let resolve_source = build(&["MATERIAL_GRAPH"])?;
        let depth_source = build(&["MATERIAL_GRAPH", "GRAPH_DEPTH_PASS"])?;
        let device = &self.device;
        let _serial = super::SerialPipelines::begin();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = |label: &str, source: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
            })
        };
        let resolve = module("ackee material graph virtual resolve", resolve_source);
        let depth = module("ackee material graph virtual depth", depth_source);
        let masked = template == MaterialTemplate::Masked;
        let pipelines = rasterer.graph_pipelines(device, &resolve, &depth, masked);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(format!(
                "material graph `{name}`'s virtual geometry pipelines do not build: {error}"
            ));
        }
        self.material_graphs
            .virtual_geometry
            .insert(graph, pipelines);
        Ok(2 + 3 * usize::from(masked))
    }

    /// Builds every graph's G-buffer pipelines: once the deferred pipeline exists.
    pub(super) fn build_graph_gbuffers(&mut self) {
        for index in 0..self.material_graphs.shaders.len() {
            match self.build_graph_gbuffer(index) {
                Ok(built) => self.material_graphs.built += built,
                Err(error) => tracing::error!(%error, "a material graph's G-buffer pipelines"),
            }
        }
    }

    /// Builds every graph's pipelines again, for new shaders or another tier.
    pub(super) fn rebuild_graph_pipelines(&mut self) {
        self.material_graphs.shadows.clear();
        self.material_graphs.motion.clear();
        self.material_graphs.virtual_geometry.clear();
        self.material_graphs.built = 0;
        for index in 0..self.material_graphs.shaders.len() {
            if let Err(error) = self.build_graph_pipelines(index) {
                tracing::error!(%error, "a material graph does not build");
            }
        }
    }
}

impl Renderer {
    /// Registers a material graph and builds every pipeline it draws with, now: a project's
    /// graphs are all known when it is cooked, so the engine registers them as it starts and
    /// no pipeline is built while frames are drawn. Registering the same shader again answers
    /// the same id.
    pub fn register_material_graph(&mut self, shader: GraphShader) -> Result<GraphId, String> {
        if !matches!(
            shader.template,
            MaterialTemplate::Lit
                | MaterialTemplate::Unlit
                | MaterialTemplate::Masked
                | MaterialTemplate::Transparent
        ) {
            return Err("a material graph blends as Lit, Unlit, Masked or Transparent".into());
        }
        let frame = self.frame.sync_mut();
        if let Some(index) = frame
            .material_graphs
            .shaders
            .iter()
            .position(|s| *s == shader)
        {
            return Ok(GraphId(index as u16 + 1));
        }
        let index = frame.material_graphs.shaders.len();
        if index + 1 >= usize::from(u16::MAX) {
            return Err("too many material graphs".into());
        }
        frame.material_graphs.shaders.push(shader);
        if let Err(error) = frame.build_graph_pipelines(index) {
            frame.material_graphs.shaders.pop();
            return Err(error);
        }
        Ok(GraphId(index as u16 + 1))
    }

    /// How many material graphs are registered.
    pub fn material_graph_count(&self) -> usize {
        self.frame.sync().material_graphs.shaders.len()
    }

    /// How many pipelines the registered graphs have built, and how long they took, in
    /// seconds: what the engine reports as the graphs' share of the start-up.
    pub fn material_graph_pipelines(&self) -> (usize, f64) {
        let graphs = &self.frame.sync().material_graphs;
        (graphs.built, graphs.seconds)
    }

    /// Writes a graph material's parameter block (74c): what an entity's own values over its
    /// instance's come to, written into the material's uniform for the next frame with nothing
    /// rebuilt. False where the handle is not a graph material.
    pub fn set_material_graph_parameters(
        &mut self,
        handle: ackee_core::Handle<super::Material>,
        parameters: &[[f32; 4]; GRAPH_PARAMETERS],
    ) -> bool {
        let Some(material) = self.assets.materials.get_mut(handle) else {
            return false;
        };
        let Some(graph) = material.desc.graph.as_mut() else {
            return false;
        };
        graph.parameters = *parameters;
        let offset = size_of::<super::MaterialUniform>() as u64;
        self.assets
            .queue
            .write_buffer(&material.uniform, offset, bytemuck::cast_slice(parameters));
        true
    }

    /// The game's time in seconds, which a graph's Time node reads: the fixed-step clock, so a
    /// replay sees the same time at the same frame.
    pub fn set_material_time(&mut self, seconds: f32) {
        self.assets.settings.material_time = seconds;
        if let Some(frame) = self.frame.eager() {
            frame.parameters.set_time(seconds);
        }
    }
}

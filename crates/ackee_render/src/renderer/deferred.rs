//! The deferred pipeline's GPU half (Phase 72, ADR 0069): the G-buffer pipelines, the surface
//! pass (decals then weather, in place), the lighting pass, and the frame's material table.
//!
//! Built the first frame that asks for deferred, as the outline pass is, and dropped whenever
//! the shaders are rebuilt; a renderer that never draws deferred never compiles any of it. Every
//! shader here is a build of the engine's own sources with `DEFERRED` (the G-buffer's entry
//! points in `common/forward_shading.wgsl`) or `MATERIAL_TABLE` (the compute passes) defined,
//! which the forward pipelines never see.

use std::borrow::Cow;
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

use super::{
    DEPTH_FORMAT, MaterialTemplate, MaterialUniform, PipelineKey, SKIN_ATTRIBUTES, SkinVertex,
    VERTEX_ATTRIBUTES, Vertex,
};

/// The four `R32Uint` targets' format, GB0 to GB4.
pub(super) const GBUFFER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;

/// The emissive target's format: `Rg11b10Ufloat` where the device can render to it (every
/// desktop GPU of the Full tier asks for the feature), else `Rgba16Float`, which costs four
/// bytes a pixel more and is otherwise the same.
pub(super) fn emissive_format(device: &wgpu::Device) -> wgpu::TextureFormat {
    match device
        .features()
        .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
    {
        true => wgpu::TextureFormat::Rg11b10Ufloat,
        false => wgpu::TextureFormat::Rgba16Float,
    }
}

/// The shaders the deferred pipeline is built from.
pub(super) struct DeferredShaders {
    /// `forward.wgsl` with `DEFERRED`: the vertex stages and the `fs_gbuffer` entry points.
    pub gbuffer: String,
    /// `meshlet_draw.wgsl` and `meshlet_mesh.wgsl` likewise, where the device draws meshlets
    /// (and has mesh shaders).
    pub meshlet: Option<String>,
    pub meshlet_mesh: Option<String>,
    pub surface: String,
    pub lighting: String,
    /// `deferred_normals.wgsl`: GB1 into the pre-pass's normal target, for the reflections.
    pub normals: String,
}

/// The layouts the G-buffer pipelines share with the forward ones.
pub(super) struct DeferredLayouts<'a> {
    pub frame: &'a wgpu::BindGroupLayout,
    pub material: &'a wgpu::BindGroupLayout,
    pub object: &'a wgpu::BindGroupLayout,
    pub skin: &'a wgpu::BindGroupLayout,
    /// The meshlet path's tables (group 3), where the device drives itself.
    pub meshlet: Option<&'a wgpu::BindGroupLayout>,
}

/// `DeferredFrame` in deferred_surface.wgsl and deferred_lighting.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct DeferredUniform {
    pub inverse_view_proj: [[f32; 4]; 4],
    pub size: [f32; 4],
    pub clear: [f32; 4],
    pub mode: [u32; 4],
}

impl DeferredUniform {
    pub fn new(
        inverse_view_proj: ackee_core::math::Mat4,
        (width, height): (u32, u32),
        clear: [f64; 4],
        view: crate::deferred::GBufferView,
    ) -> Self {
        Self {
            inverse_view_proj: inverse_view_proj.to_cols_array_2d(),
            size: [
                width as f32,
                height as f32,
                1.0 / width.max(1) as f32,
                1.0 / height.max(1) as f32,
            ],
            clear: clear.map(|c| c as f32),
            mode: [view.code(), 1, 0, 0],
        }
    }
}

/// The views a deferred frame's passes read and write, from the graph.
pub(super) struct DeferredTargets<'a> {
    pub gbuffer: [&'a wgpu::TextureView; 5],
    pub emissive: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub normals: &'a wgpu::TextureView,
    pub scatter: &'a wgpu::TextureView,
}

pub(super) struct DeferredGpu {
    /// One G-buffer pipeline for each [`PipelineKey::reuse_key`] the forward pass's reuse
    /// pipelines have: both faces, no depth write, the depth test over the pre-pass's.
    gbuffer: HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// The same for the GPU-driven meshlet path, through its vertex stage and, where the device
    /// has them, its mesh shader: the keys the forward pass's `meshlet_reuse` has.
    meshlet: HashMap<PipelineKey, wgpu::RenderPipeline>,
    meshlet_tasks: HashMap<PipelineKey, wgpu::RenderPipeline>,
    emissive_format: wgpu::TextureFormat,
    surface_layout: wgpu::BindGroupLayout,
    surface: wgpu::ComputePipeline,
    lighting_layout: wgpu::BindGroupLayout,
    lighting: wgpu::ComputePipeline,
    normals_layout: wgpu::BindGroupLayout,
    normals: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    /// The frame's materials, at their slots: each material the G-buffer pass drew, copied from
    /// its uniform before the compute passes read it.
    table: wgpu::Buffer,
    table_slots: u32,
}

/// One material's entry in the table: its whole uniform.
const MATERIAL_BYTES: u64 = size_of::<MaterialUniform>() as u64;

impl DeferredGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        cache: Option<&wgpu::PipelineCache>,
        shaders: &DeferredShaders,
        layouts: &DeferredLayouts<'_>,
        early_feedback: bool,
    ) -> Self {
        let emissive_format = emissive_format(device);
        let gbuffer_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee g-buffer shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(&shaders.gbuffer)),
        });
        let static_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee g-buffer layout"),
            bind_group_layouts: &[
                Some(layouts.frame),
                Some(layouts.material),
                Some(layouts.object),
            ],
            immediate_size: 0,
        });
        let skinned_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee skinned g-buffer layout"),
            bind_group_layouts: &[
                Some(layouts.frame),
                Some(layouts.material),
                Some(layouts.object),
                Some(layouts.skin),
            ],
            immediate_size: 0,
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
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let targets = [
            target(GBUFFER_FORMAT),
            target(GBUFFER_FORMAT),
            target(GBUFFER_FORMAT),
            target(GBUFFER_FORMAT),
            target(GBUFFER_FORMAT),
            target(emissive_format),
        ];
        let mut gbuffer = HashMap::new();
        for template in [
            MaterialTemplate::Lit,
            MaterialTemplate::Masked,
            MaterialTemplate::Unlit,
        ] {
            for (skinned, mirrored) in [(false, false), (false, true), (true, false), (true, true)]
            {
                let key = PipelineKey {
                    template,
                    skinned,
                    double_sided: true,
                    morphing: false,
                    graph: 0,
                    mirrored,
                };
                let entry = match (template, early_feedback) {
                    (MaterialTemplate::Masked, false) => "fs_gbuffer_masked",
                    (MaterialTemplate::Masked, true) => "fs_gbuffer_masked_early",
                    (MaterialTemplate::Unlit, false) => "fs_gbuffer_unlit",
                    (MaterialTemplate::Unlit, true) => "fs_gbuffer_unlit_early",
                    (_, false) => "fs_gbuffer",
                    (_, true) => "fs_gbuffer_early",
                };
                let (layout, vertex_entry, buffers): (
                    _,
                    _,
                    Vec<Option<wgpu::VertexBufferLayout<'_>>>,
                ) = match skinned {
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
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ackee g-buffer pipeline"),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module: &gbuffer_shader,
                        entry_point: Some(vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &buffers,
                    },
                    // Both faces, as the pre-pass drew them: its depth is what is tested.
                    // Which of them is the front still says which way the normal points.
                    primitive: wgpu::PrimitiveState {
                        front_face: super::front_face(mirrored),
                        ..Default::default()
                    },
                    // The pre-pass's depth, not written. Less-or-equal rather than equal, as
                    // the forward pass's depth reuse tests: the pre-pass and this pass place
                    // their vertices with different shaders, which promise the same depth to
                    // within rounding and no closer.
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &gbuffer_shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache,
                });
                gbuffer.insert(key, pipeline);
            }
        }
        let depth_state = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let entry = |template, early| match (template, early) {
            (MaterialTemplate::Masked, false) => "fs_gbuffer_masked",
            (MaterialTemplate::Masked, true) => "fs_gbuffer_masked_early",
            (MaterialTemplate::Unlit, false) => "fs_gbuffer_unlit",
            (MaterialTemplate::Unlit, true) => "fs_gbuffer_unlit_early",
            (_, false) => "fs_gbuffer",
            (_, true) => "fs_gbuffer_early",
        };
        // The meshlet path draws static, unskinned keys only (a skinned mesh is posed, not
        // fetched), so its keys are the three templates, unskinned.
        let meshlet_keys = [
            MaterialTemplate::Lit,
            MaterialTemplate::Masked,
            MaterialTemplate::Unlit,
        ]
        .map(|template| PipelineKey {
            template,
            skinned: false,
            double_sided: true,
            morphing: false,
            graph: 0,
            // A mirrored draw is never a meshlet bucket's.
            mirrored: false,
        });
        let mut meshlet = HashMap::new();
        let mut meshlet_tasks = HashMap::new();
        if let Some(group) = layouts.meshlet {
            let meshlet_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee meshlet g-buffer layout"),
                bind_group_layouts: &[
                    Some(layouts.frame),
                    Some(layouts.material),
                    Some(layouts.object),
                    Some(group),
                ],
                immediate_size: 0,
            });
            if let Some(source) = shaders.meshlet.as_deref() {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee meshlet g-buffer shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
                for key in meshlet_keys {
                    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some("ackee meshlet g-buffer pipeline"),
                        layout: Some(&meshlet_layout),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("vs_meshlet"),
                            compilation_options: Default::default(),
                            buffers: &[],
                        },
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: Some(depth_state.clone()),
                        multisample: Default::default(),
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some(entry(key.template, early_feedback)),
                            compilation_options: Default::default(),
                            targets: &targets,
                        }),
                        multiview_mask: None,
                        cache,
                    });
                    meshlet.insert(key, pipeline);
                }
            }
            if let Some(source) = shaders.meshlet_mesh.as_deref() {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("ackee meshlet mesh g-buffer shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
                });
                for key in meshlet_keys {
                    let pipeline = device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
                        label: Some("ackee meshlet mesh g-buffer pipeline"),
                        layout: Some(&meshlet_layout),
                        task: None,
                        mesh: wgpu::MeshState {
                            module: &module,
                            entry_point: Some("ms_meshlet"),
                            compilation_options: crate::shader::mesh_stage_options(),
                        },
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: Some(depth_state.clone()),
                        multisample: Default::default(),
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some(entry(key.template, early_feedback)),
                            compilation_options: Default::default(),
                            targets: &targets,
                        }),
                        multiview: None,
                        cache,
                    });
                    meshlet_tasks.insert(key, pipeline);
                }
            }
        }

        let compute = wgpu::ShaderStages::COMPUTE;
        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let uint = wgpu::TextureSampleType::Uint;
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let read_write = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::ReadWrite,
                format: GBUFFER_FORMAT,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let table_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let surface_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee deferred surface layout"),
            entries: &[
                uniform_entry,
                read_write(1),
                read_write(2),
                texture(3, uint),
                read_write(4),
                read_write(5),
                texture(6, wgpu::TextureSampleType::Depth),
                table_entry(7),
            ],
        });
        let lighting_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee deferred lighting layout"),
            entries: &[
                uniform_entry,
                texture(1, uint),
                texture(2, uint),
                texture(3, uint),
                texture(4, uint),
                texture(5, uint),
                texture(6, float),
                texture(7, wgpu::TextureSampleType::Depth),
                texture(8, float),
                texture(9, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: compute,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: crate::post::HDR_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                table_entry(11),
            ],
        });
        let compute_pipeline = |label, source: &str, layout: &wgpu::BindGroupLayout, entry| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                // Group 1 is the material's in a raster pass; here the material comes from
                // the table, and the group is left out.
                bind_group_layouts: &[Some(layouts.frame), None, Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let surface = compute_pipeline(
            "ackee deferred surface",
            &shaders.surface,
            &surface_layout,
            "cs_surface",
        );
        let lighting = compute_pipeline(
            "ackee deferred lighting",
            &shaders.lighting,
            &lighting_layout,
            "cs_light",
        );
        // GB1 into the pre-pass's normal target (D5): red, green and blue, the alpha left as the
        // pre-pass wrote it.
        let normals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee deferred normals layout"),
            entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }),
        });
        let normals_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee deferred normals"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(&shaders.normals)),
        });
        let normals_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee deferred normals"),
                bind_group_layouts: &[Some(&normals_layout)],
                immediate_size: 0,
            });
        let normals = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee deferred normals"),
            layout: Some(&normals_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &normals_module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &normals_module,
                entry_point: Some("fs_normals"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::screen_space::NORMAL_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::RED
                        | wgpu::ColorWrites::GREEN
                        | wgpu::ColorWrites::BLUE,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee deferred frame"),
            size: size_of::<DeferredUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let table_slots = 64;
        let table = Self::table_buffer(device, table_slots);
        Self {
            gbuffer,
            meshlet,
            meshlet_tasks,
            emissive_format,
            surface_layout,
            surface,
            lighting_layout,
            lighting,
            normals_layout,
            normals,
            uniform,
            table,
            table_slots,
        }
    }

    fn table_buffer(device: &wgpu::Device, slots: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee deferred material table"),
            size: u64::from(slots) * MATERIAL_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(super) fn emissive_format(&self) -> wgpu::TextureFormat {
        self.emissive_format
    }

    /// The G-buffer pipeline a forward key draws through: its reuse key's.
    pub(super) fn gbuffer_pipeline(&self, key: PipelineKey) -> Option<&wgpu::RenderPipeline> {
        key.reuse_key().and_then(|reused| self.gbuffer.get(&reused))
    }

    /// Adds a material graph's G-buffer pipeline (Phase 74), under a key carrying the graph.
    pub(super) fn insert_gbuffer(&mut self, key: PipelineKey, pipeline: wgpu::RenderPipeline) {
        self.gbuffer.insert(key, pipeline);
    }

    /// The G-buffer pipeline a meshlet bucket's key draws through, on the mesh-shader path
    /// (`tasks`) or the vertex one.
    pub(super) fn meshlet_pipeline(
        &self,
        key: PipelineKey,
        tasks: bool,
    ) -> Option<&wgpu::RenderPipeline> {
        let reused = key.reuse_key()?;
        let reused = PipelineKey {
            skinned: false,
            ..reused
        };
        match tasks {
            true => self.meshlet_tasks.get(&reused),
            false => self.meshlet.get(&reused),
        }
    }

    /// The frame's uniform, and a table with room for every slot up to `slots`.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniform: &DeferredUniform,
        slots: u32,
    ) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniform));
        if slots > self.table_slots {
            self.table_slots = slots.next_power_of_two();
            self.table = Self::table_buffer(device, self.table_slots);
        }
    }

    /// Copies each material the G-buffer pass drew into its slot of the table.
    pub(super) fn copy_materials<'m>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        materials: impl IntoIterator<Item = (u32, &'m wgpu::Buffer)>,
    ) {
        for (slot, uniform) in materials {
            if slot >= self.table_slots {
                continue;
            }
            encoder.copy_buffer_to_buffer(
                uniform,
                0,
                &self.table,
                u64::from(slot) * MATERIAL_BYTES,
                MATERIAL_BYTES,
            );
        }
    }

    /// Begins the G-buffer pass: its six targets cleared to nothing (shading model 0), over the
    /// pre-pass's depth.
    pub(super) fn begin_gbuffer<'e>(
        encoder: &'e mut wgpu::CommandEncoder,
        targets: &DeferredTargets<'_>,
    ) -> wgpu::RenderPass<'e> {
        let clear = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let [gb0, gb1, gb2, gb3, gb4] = targets.gbuffer;
        encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee g-buffer"),
                color_attachments: &[
                    clear(gb0),
                    clear(gb1),
                    clear(gb2),
                    clear(gb3),
                    clear(gb4),
                    clear(targets.emissive),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: targets.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: crate::gpu_timing::stamp().render(),
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime()
    }

    fn dispatch(
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &wgpu::ComputePipeline,
        frame_group: &wgpu::BindGroup,
        group: &wgpu::BindGroup,
        (width, height): (u32, u32),
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, frame_group, &[]);
        pass.set_bind_group(2, group, &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
    }

    /// The decals and the weather, in place on the G-buffer.
    pub(super) fn record_surface(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_group: &wgpu::BindGroup,
        targets: &DeferredTargets<'_>,
        size: (u32, u32),
    ) {
        let [gb0, gb1, gb2, gb3, gb4] = targets.gbuffer;
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee deferred surface group"),
            layout: &self.surface_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                view(1, gb0),
                view(2, gb1),
                view(3, gb2),
                view(4, gb3),
                view(5, gb4),
                view(6, targets.depth),
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: self.table.as_entire_binding(),
                },
            ],
        });
        Self::dispatch(
            encoder,
            "ackee deferred surface",
            &self.surface,
            frame_group,
            &group,
            size,
        );
    }

    /// The shading normals and roughness of the G-buffer, decals and weather in them, into the
    /// pre-pass's normal target (`normals`), for the reflections that run after it (D5).
    pub(super) fn record_normals(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DeferredTargets<'_>,
    ) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee deferred normals group"),
            layout: &self.normals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(targets.gbuffer[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(targets.gbuffer[4]),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee deferred normals"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: targets.normals,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.normals);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The lights, the ambient chain, the haze and the fog over the G-buffer, into `hdr`.
    pub(super) fn record_lighting(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_group: &wgpu::BindGroup,
        targets: &DeferredTargets<'_>,
        hdr: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let [gb0, gb1, gb2, gb3, gb4] = targets.gbuffer;
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee deferred lighting group"),
            layout: &self.lighting_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                view(1, gb0),
                view(2, gb1),
                view(3, gb2),
                view(4, gb3),
                view(5, gb4),
                view(6, targets.emissive),
                view(7, targets.depth),
                view(8, targets.normals),
                view(9, targets.scatter),
                view(10, hdr),
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: self.table.as_entire_binding(),
                },
            ],
        });
        Self::dispatch(
            encoder,
            "ackee deferred lighting",
            &self.lighting,
            frame_group,
            &group,
            size,
        );
    }
}

/// One G-buffer pipeline for `key` from `module` (`forward.wgsl` built with `DEFERRED`), as
/// [`DeferredGpu::new`] builds a template's: for a material graph's own copy of the shader
/// (Phase 74, `renderer/graphs.rs`).
pub(super) fn gbuffer_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    module: &wgpu::ShaderModule,
    layouts: &DeferredLayouts<'_>,
    key: PipelineKey,
    early_feedback: bool,
) -> wgpu::RenderPipeline {
    let emissive_format = emissive_format(device);
    let groups: Vec<Option<&wgpu::BindGroupLayout>> = match key.skinned {
        true => vec![
            Some(layouts.frame),
            Some(layouts.material),
            Some(layouts.object),
            Some(layouts.skin),
        ],
        false => vec![
            Some(layouts.frame),
            Some(layouts.material),
            Some(layouts.object),
        ],
    };
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee material graph g-buffer layout"),
        bind_group_layouts: &groups,
        immediate_size: 0,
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
    let buffers = match key.skinned {
        true => vec![Some(vertex_layout), Some(skin_vertex_layout)],
        false => vec![Some(vertex_layout)],
    };
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    let targets = [
        target(GBUFFER_FORMAT),
        target(GBUFFER_FORMAT),
        target(GBUFFER_FORMAT),
        target(GBUFFER_FORMAT),
        target(GBUFFER_FORMAT),
        target(emissive_format),
    ];
    let entry = match (key.template, early_feedback) {
        (MaterialTemplate::Masked, false) => "fs_gbuffer_masked",
        (MaterialTemplate::Masked, true) => "fs_gbuffer_masked_early",
        (MaterialTemplate::Unlit, false) => "fs_gbuffer_unlit",
        (MaterialTemplate::Unlit, true) => "fs_gbuffer_unlit_early",
        (_, false) => "fs_gbuffer",
        (_, true) => "fs_gbuffer_early",
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ackee material graph g-buffer pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(if key.skinned { "vs_skinned" } else { "vs_main" }),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState {
            front_face: super::front_face(key.mirrored),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache,
    })
}

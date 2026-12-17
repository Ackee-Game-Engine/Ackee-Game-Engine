//! Sprites and particles: pipelines, and the per-frame vertex and instance data.
//!
//! Sprites (with tilemaps' tiles and 2D skeletons' meshes among them) draw with one of two
//! pipelines. Without 2D lights, the plain one, exactly as it always has. With them
//! (Phase 58c), the lit one: each light's visibility polygon is drawn into a layer of a mask
//! texture first ([`Lights2dGpu`]), and the sprites' fragments add up the lights that reach
//! them through those masks, softened, and as their normal maps face them.

use crate::graph::BeginPass as _;
use std::borrow::Cow;
use std::ops::Range;

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::components::Sprite;
use crate::particles::{EmitterParams, ParticleEmitter, ParticleInstance, ParticleState};
use crate::renderer::GpuTexture;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct SpriteVertex {
    position: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// A lit sprite's vertex (Phase 58c): a [`SpriteVertex`] and the sprite's axes in the world,
/// for its normal map (zero without one).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct LitSpriteVertex {
    position: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
    /// xy: the sprite's x axis in the world, zw: its y axis, both unit length and turned by
    /// its flips.
    axes: [f32; 4],
}

/// What [`build_sprites`] builds: the plain sprite vertex, or the lit one.
pub(crate) trait SpriteCorner: Copy {
    /// Whether the vertex carries a normal map's axes, and batches split by normal map.
    const LIT: bool;
    fn corner(position: [f32; 3], uv: [f32; 2], color: [f32; 4], axes: [f32; 4]) -> Self;
}

impl SpriteCorner for SpriteVertex {
    const LIT: bool = false;
    fn corner(position: [f32; 3], uv: [f32; 2], color: [f32; 4], _: [f32; 4]) -> Self {
        Self {
            position,
            uv,
            color,
        }
    }
}

impl SpriteCorner for LitSpriteVertex {
    const LIT: bool = true;
    fn corner(position: [f32; 3], uv: [f32; 2], color: [f32; 4], axes: [f32; 4]) -> Self {
        Self {
            position,
            uv,
            color,
            axes,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct ViewUniform {
    pub(crate) view_proj: [[f32; 4]; 4],
    pub(crate) right: [f32; 4],
    pub(crate) up: [f32; 4],
    /// x, y: the projection's depth scale and offset; z: 1 for orthographic; w: 1 when the
    /// scene depth is bound (Phase 41b's soft particles).
    pub(crate) depth: [f32; 4],
    /// xyz: the camera's position, which trails turn to face (Phase 41e).
    pub(crate) eye: [f32; 4],
}

/// Which texture a batch uses: an uploaded texture, or a built-in default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum OverlayTexture {
    Texture(Handle<GpuTexture>),
    White,
    SoftDot,
}

pub(crate) struct SpriteBatch {
    pub(crate) texture: OverlayTexture,
    /// The normal map, for the lit pipeline (always `None` for the plain one).
    pub(crate) normal: Option<Handle<GpuTexture>>,
    pub(crate) vertices: Range<u32>,
}

pub(crate) struct ParticleBatch {
    pub(crate) texture: OverlayTexture,
    pub(crate) additive: bool,
    /// Shaded by the scene's lights.
    pub(crate) lit: bool,
    pub(crate) instances: Range<u32>,
}

pub(crate) struct Overlay {
    pub(crate) sprite_pipeline: wgpu::RenderPipeline,
    pub(crate) particle_alpha_pipeline: wgpu::RenderPipeline,
    pub(crate) particle_additive_pipeline: wgpu::RenderPipeline,
    /// Particles shaded by the scene's lights (bind group 0 is the frame).
    pub(crate) particle_lit_alpha_pipeline: wgpu::RenderPipeline,
    pub(crate) particle_lit_additive_pipeline: wgpu::RenderPipeline,
    pub(crate) texture_layout: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) view_buffer: wgpu::Buffer,
    pub(crate) view_bind_group: wgpu::BindGroup,
    view_layout: wgpu::BindGroupLayout,
    no_depth: wgpu::TextureView,
    pub(crate) sprite_buffer: wgpu::Buffer,
    sprite_capacity: usize,
    /// The last frame's sprite vertices, kept so the next frame builds into the same memory
    /// ([`build_sprites`]) instead of a new allocation as large.
    pub(crate) sprite_vertices: Vec<SpriteVertex>,
    pub(crate) particle_buffer: wgpu::Buffer,
    particle_capacity: usize,
    /// Bumped when the particle buffer is replaced (the compute pass writes into it).
    pub(crate) particle_generation: u64,
    /// Trails, blended and added (Phase 41e).
    pub(crate) trail_alpha_pipeline: wgpu::RenderPipeline,
    pub(crate) trail_additive_pipeline: wgpu::RenderPipeline,
    pub(crate) trail_buffer: wgpu::Buffer,
    trail_capacity: usize,
    /// Sprites lit by 2D lights (Phase 58c).
    pub(crate) lights_2d: Lights2dGpu,
}

impl Overlay {
    pub(crate) fn new(
        device: &wgpu::Device,
        hdr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        shader_source: &str,
        lit_source: &str,
        frame_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee overlay shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader_source)),
        });
        let lit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee lit particle shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(lit_source)),
        });
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee overlay view layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    // Lit particles read the camera's axes in the fragment shader too.
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The pre-pass's depth, read texel by texel for soft particles (Phase 41b).
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let texture_layout = crate::ui::texture_layout(device, "ackee overlay texture layout");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee overlay layout"),
            bind_group_layouts: &[Some(&view_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        // Lit particles shade like the forward pass, so the frame is their first bind group.
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee lit particle layout"),
            bind_group_layouts: &[
                Some(frame_layout),
                Some(&texture_layout),
                Some(&view_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = |label: &str,
                        entry: &str,
                        buffer: wgpu::VertexBufferLayout<'_>,
                        blend: wgpu::BlendState| {
            let lit = entry == "vs_lit_particle";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(if lit { &lit_layout } else { &layout }),
                vertex: wgpu::VertexState {
                    module: if lit { &lit_shader } else { &shader },
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(buffer)],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: if lit { &lit_shader } else { &shader },
                    entry_point: Some(if lit { "fs_lit_particle" } else { "fs_main" }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: hdr_format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let sprite_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<SpriteVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4],
        };
        // A trail segment's two ends (Phase 41e): position, width, tangent, u, colour each.
        const TRAIL_ATTRIBUTES: [wgpu::VertexAttribute; 10] = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32, 4 => Float32x4,
            5 => Float32x3, 6 => Float32, 7 => Float32x3, 8 => Float32, 9 => Float32x4
        ];
        let trail_layout = || wgpu::VertexBufferLayout {
            array_stride: size_of::<crate::trails::TrailSegment>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &TRAIL_ATTRIBUTES,
        };
        const PARTICLE_ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x4, 3 => Float32, 4 => Float32,
            5 => Float32x2, 6 => Float32, 7 => Float32x3
        ];
        let particle_layout = || wgpu::VertexBufferLayout {
            array_stride: size_of::<ParticleInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &PARTICLE_ATTRIBUTES,
        };
        let sprite_pipeline = pipeline(
            "ackee sprite pipeline",
            "vs_sprite",
            sprite_layout,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let particle_alpha_pipeline = pipeline(
            "ackee particle pipeline",
            "vs_particle",
            particle_layout(),
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let particle_lit_alpha_pipeline = pipeline(
            "ackee lit particle pipeline",
            "vs_lit_particle",
            particle_layout(),
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let particle_lit_additive_pipeline = pipeline(
            "ackee lit additive particle pipeline",
            "vs_lit_particle",
            particle_layout(),
            additive,
        );
        let particle_additive_pipeline = pipeline(
            "ackee additive particle pipeline",
            "vs_particle",
            particle_layout(),
            additive,
        );
        let trail_alpha_pipeline = pipeline(
            "ackee trail pipeline",
            "vs_trail",
            trail_layout(),
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let trail_additive_pipeline = pipeline(
            "ackee additive trail pipeline",
            "vs_trail",
            trail_layout(),
            additive,
        );
        let lights_2d = Lights2dGpu::new(
            device,
            &shader,
            &view_layout,
            hdr_format,
            depth_format,
            cache,
        );

        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee overlay view"),
            size: size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Stands in for the scene depth in a frame without one: soft particles are not soft
        // then (the view uniform says so), and the binding is still filled.
        let no_depth = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee overlay no depth"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let view_bind_group = Self::view_group(device, &view_layout, &view_buffer, &no_depth);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee overlay sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            sprite_pipeline,
            particle_alpha_pipeline,
            particle_additive_pipeline,
            particle_lit_alpha_pipeline,
            particle_lit_additive_pipeline,
            texture_layout,
            sampler,
            view_buffer,
            view_bind_group,
            view_layout,
            no_depth,
            sprite_buffer: buffer(
                device,
                "ackee sprite vertices",
                256 * size_of::<SpriteVertex>(),
            ),
            sprite_capacity: 256,
            sprite_vertices: Vec::new(),
            particle_buffer: buffer(
                device,
                "ackee particle instances",
                256 * size_of::<ParticleInstance>(),
            ),
            particle_capacity: 256,
            particle_generation: 0,
            trail_alpha_pipeline,
            trail_additive_pipeline,
            trail_buffer: buffer(
                device,
                "ackee trail segments",
                64 * size_of::<crate::trails::TrailSegment>(),
            ),
            trail_capacity: 64,
            lights_2d,
        }
    }

    fn view_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buffer: &wgpu::Buffer,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee overlay view bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        })
    }

    /// Binds this frame's scene depth for soft particles, or the stand-in without one.
    pub(crate) fn bind_depth(&mut self, device: &wgpu::Device, depth: Option<&wgpu::TextureView>) {
        self.view_bind_group = Self::view_group(
            device,
            &self.view_layout,
            &self.view_buffer,
            depth.unwrap_or(&self.no_depth),
        );
    }

    /// The pipeline for a particle batch.
    pub(crate) fn particle_pipeline(&self, lit: bool, additive: bool) -> &wgpu::RenderPipeline {
        match (lit, additive) {
            (false, false) => &self.particle_alpha_pipeline,
            (false, true) => &self.particle_additive_pipeline,
            (true, false) => &self.particle_lit_alpha_pipeline,
            (true, true) => &self.particle_lit_additive_pipeline,
        }
    }

    pub(crate) fn reserve_particles(&mut self, device: &wgpu::Device, count: usize) {
        if count > self.particle_capacity {
            self.particle_capacity = count.next_power_of_two();
            self.particle_buffer = buffer(
                device,
                "ackee particle instances",
                self.particle_capacity * size_of::<ParticleInstance>(),
            );
            self.particle_generation += 1;
        }
    }

    /// Uploads sprite vertices and particle instances, growing the buffers as needed.
    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sprites: &[SpriteVertex],
        particles: &[ParticleInstance],
    ) {
        if sprites.len() > self.sprite_capacity {
            self.sprite_capacity = sprites.len().next_power_of_two();
            self.sprite_buffer = buffer(
                device,
                "ackee sprite vertices",
                self.sprite_capacity * size_of::<SpriteVertex>(),
            );
        }
        self.reserve_particles(device, particles.len());
        if !sprites.is_empty() {
            queue.write_buffer(&self.sprite_buffer, 0, bytemuck::cast_slice(sprites));
        }
        if !particles.is_empty() {
            queue.write_buffer(&self.particle_buffer, 0, bytemuck::cast_slice(particles));
        }
    }
}

impl Overlay {
    /// Uploads a frame's trail segments, growing the buffer as needed (Phase 41e).
    pub(crate) fn upload_trails(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        segments: &[crate::trails::TrailSegment],
    ) {
        if segments.len() > self.trail_capacity {
            self.trail_capacity = segments.len().next_power_of_two();
            self.trail_buffer = buffer(
                device,
                "ackee trail segments",
                self.trail_capacity * size_of::<crate::trails::TrailSegment>(),
            );
        }
        if !segments.is_empty() {
            queue.write_buffer(&self.trail_buffer, 0, bytemuck::cast_slice(segments));
        }
    }

    /// The pipeline for a batch of trails.
    pub(crate) fn trail_pipeline(&self, additive: bool) -> &wgpu::RenderPipeline {
        match additive {
            true => &self.trail_additive_pipeline,
            false => &self.trail_alpha_pipeline,
        }
    }
}

fn buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(1) as u64,
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A sprite's or a mesh's axes in the world for its normal map, turned by its flips; zero
/// without a normal map or for the plain pipeline.
fn axes<V: SpriteCorner>(matrix: &Mat4, mapped: bool, flip: [bool; 2]) -> [f32; 4] {
    if !V::LIT || !mapped {
        return [0.0; 4];
    }
    let sign = |flipped: bool| if flipped { -1.0 } else { 1.0 };
    let x = matrix.x_axis.truncate().truncate().normalize_or_zero() * sign(flip[0]);
    let y = matrix.y_axis.truncate().truncate().normalize_or_zero() * sign(flip[1]);
    [x.x, x.y, y.x, y.y]
}

/// Adds a run of vertices to the last batch when it draws with the same textures, or starts a
/// batch.
fn batch(
    batches: &mut Vec<SpriteBatch>,
    texture: OverlayTexture,
    normal: Option<Handle<GpuTexture>>,
    vertices: Range<u32>,
) {
    match batches.last_mut() {
        Some(batch) if batch.texture == texture && batch.normal == normal => {
            batch.vertices.end = vertices.end
        }
        _ => batches.push(SpriteBatch {
            texture,
            normal,
            vertices,
        }),
    }
}

/// A mesh's triangles, placed by its matrix, as vertices.
fn push_mesh<V: SpriteCorner>(
    matrix: &Mat4,
    mesh: &crate::two_d::SpriteMesh,
    vertices: &mut Vec<V>,
    batches: &mut Vec<SpriteBatch>,
) {
    let axes = axes::<V>(matrix, mesh.normal_map.is_some(), [false; 2]);
    let start = vertices.len() as u32;
    for &index in &mesh.indices {
        let (Some(&[x, y]), Some(&uv)) = (
            mesh.positions.get(index as usize),
            mesh.uvs.get(index as usize),
        ) else {
            continue;
        };
        let position = matrix.transform_point3(Vec3::new(x, y, 0.0));
        vertices.push(V::corner(position.to_array(), uv, mesh.color, axes));
    }
    let texture = mesh
        .texture
        .map_or(OverlayTexture::White, OverlayTexture::Texture);
    let normal = if V::LIT { mesh.normal_map } else { None };
    batch(batches, texture, normal, start..vertices.len() as u32);
}

/// World-space vertices for sprites and sprite meshes (2D skeletons' mesh slots), sorted by
/// layer and then back to front along Z (a mesh before a sprite it ties with), and batched by
/// texture -- and, lit, by normal map -- into `vertices` (cleared first, so a frame reuses the
/// last one's memory). Without meshes, the plain vertices are what they always were.
pub(crate) fn build_sprites<V: SpriteCorner>(
    sprites: &mut [(Mat4, Sprite)],
    meshes: &mut [(Mat4, crate::two_d::SpriteMesh)],
    vertices: &mut Vec<V>,
) -> Vec<SpriteBatch> {
    sprites.sort_by(|a, b| {
        a.1.layer
            .cmp(&b.1.layer)
            .then(a.0.w_axis.z.total_cmp(&b.0.w_axis.z))
    });
    meshes.sort_by(|a, b| {
        a.1.layer
            .cmp(&b.1.layer)
            .then(a.0.w_axis.z.total_cmp(&b.0.w_axis.z))
    });
    vertices.clear();
    vertices.reserve(sprites.len() * 6 + meshes.iter().map(|m| m.1.indices.len()).sum::<usize>());
    let mut batches: Vec<SpriteBatch> = Vec::new();
    let mut meshes = meshes.iter().peekable();
    for (matrix, sprite) in sprites.iter() {
        while let Some((m, mesh)) = meshes.next_if(|(m, mesh)| {
            mesh.layer
                .cmp(&sprite.layer)
                .then(m.w_axis.z.total_cmp(&matrix.w_axis.z))
                .is_le()
        }) {
            push_mesh(m, mesh, vertices, &mut batches);
        }
        let [w, h] = sprite.size;
        let [ax, ay] = sprite.anchor;
        let (x0, x1) = (-ax * w, (1.0 - ax) * w);
        let (y0, y1) = (-ay * h, (1.0 - ay) * h);
        let [mut u0, mut v0, mut u1, mut v1] = sprite.uv_rect;
        if sprite.flip_x {
            std::mem::swap(&mut u0, &mut u1);
        }
        if sprite.flip_y {
            std::mem::swap(&mut v0, &mut v1);
        }
        // Image rows run top to bottom, so the top edge (y1) samples v0.
        let corners = [
            (x0, y0, u0, v1),
            (x1, y0, u1, v1),
            (x1, y1, u1, v0),
            (x0, y1, u0, v0),
        ];
        // Each corner once, then the two triangles from them.
        let axes = axes::<V>(
            matrix,
            sprite.normal_map.is_some(),
            [sprite.flip_x, sprite.flip_y],
        );
        let corners = corners.map(|(x, y, u, v)| {
            let position = matrix.transform_point3(Vec3::new(x, y, 0.0));
            V::corner(position.to_array(), [u, v], sprite.color, axes)
        });
        let start = vertices.len() as u32;
        for i in [0, 1, 2, 0, 2, 3] {
            vertices.push(corners[i]);
        }
        let texture = sprite
            .texture
            .map_or(OverlayTexture::White, OverlayTexture::Texture);
        let normal = if V::LIT { sprite.normal_map } else { None };
        batch(&mut batches, texture, normal, start..vertices.len() as u32);
    }
    for (m, mesh) in meshes {
        push_mesh(m, mesh, vertices, &mut batches);
    }
    batches
}

// ----- 2D lights per pixel (Phase 58c) -------------------------------------------------------

/// The most 2D lights a frame shades with; past it, the ones nearest the camera.
pub(crate) const MAX_LIGHTS_2D: usize = 16;
/// Texels a side of each light's mask, which spans the light's radius each way.
pub(crate) const MASK_SIZE: u32 = 512;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct Light2dUniform {
    /// x, y, radius, intensity.
    origin: [f32; 4],
    /// Linear RGB, height.
    color: [f32; 4],
    /// The mask's layer (-1 without shadows), the soft edge's width at the radius.
    shadow: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Lights2dUniform {
    /// The ambient, and how many lights.
    ambient: [f32; 4],
    lights: [Light2dUniform; MAX_LIGHTS_2D],
}

/// The lit sprite pipeline, the light masks and what the shader reads of the lights.
pub(crate) struct Lights2dGpu {
    pub(crate) pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    /// Group 1 of the lit pipeline: the colour texture, the sampler and the normal map.
    material_layout: wgpu::BindGroupLayout,
    lights_layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    masks: wgpu::Texture,
    mask_views: Vec<wgpu::TextureView>,
    mask_sampler: wgpu::Sampler,
    /// Group 2: the lights, their masks and the masks' sampler.
    pub(crate) lights_group: wgpu::BindGroup,
    mask_vertices: wgpu::Buffer,
    mask_capacity: usize,
    /// Each mask layer's triangles in `mask_vertices`.
    mask_draws: Vec<Range<u32>>,
    pub(crate) vertex_buffer: wgpu::Buffer,
    capacity: usize,
    /// The last frame's lit vertices, kept so the next frame builds into the same memory.
    pub(crate) vertices: Vec<LitSpriteVertex>,
}

fn mask_texture(device: &wgpu::Device, layers: u32) -> (wgpu::Texture, Vec<wgpu::TextureView>) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee 2D light masks"),
        size: wgpu::Extent3d {
            width: MASK_SIZE,
            height: MASK_SIZE,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let views = (0..layers)
        .map(|layer| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("ackee 2D light mask layer"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    (texture, views)
}

impl Lights2dGpu {
    fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        view_layout: &wgpu::BindGroupLayout,
        hdr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee lit sprite material layout"),
            entries: &[texture_entry(0), sampler_entry(1), texture_entry(2)],
        });
        let lights_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee 2D lights layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler_entry(2),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee lit sprite layout"),
            bind_group_layouts: &[
                Some(view_layout),
                Some(&material_layout),
                Some(&lights_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee lit sprite pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_sprite_lit"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<LitSpriteVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_sprite_lit"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let mask_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee 2D light mask layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let mask_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee 2D light mask pipeline"),
            layout: Some(&mask_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_light_mask"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<[f32; 2]>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_light_mask"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee 2D lights"),
            size: size_of::<Lights2dUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mask_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee 2D light mask sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (masks, mask_views) = mask_texture(device, 1);
        let lights_group = Self::group(device, &lights_layout, &uniform, &masks, &mask_sampler);
        Self {
            pipeline,
            mask_pipeline,
            material_layout,
            lights_layout,
            uniform,
            masks,
            mask_views,
            mask_sampler,
            lights_group,
            mask_vertices: buffer(device, "ackee 2D light mask triangles", 256 * 8),
            mask_capacity: 256,
            mask_draws: Vec::new(),
            vertex_buffer: buffer(
                device,
                "ackee lit sprite vertices",
                256 * size_of::<LitSpriteVertex>(),
            ),
            capacity: 256,
            vertices: Vec::new(),
        }
    }

    fn group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        masks: &wgpu::Texture,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        let view = masks.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ackee 2D light masks"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee 2D lights"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Group 1 for a lit batch: its texture, the sampler, and its normal map (its own texture
    /// again without one: a sprite without a normal map has no axes, and the shader does not
    /// use what it samples there).
    pub(crate) fn material(
        &self,
        device: &wgpu::Device,
        color: &wgpu::TextureView,
        normal: Option<&wgpu::TextureView>,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee lit sprite material"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal.unwrap_or(color)),
                },
            ],
        })
    }

    /// The frame's lights into the uniform, each shadowed light's mask polygon into the mask
    /// triangles, and the lit vertices `build_sprites` built into the vertex buffer. With more
    /// lights than [`MAX_LIGHTS_2D`], the ones nearest `camera` (in the plane).
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lighting: &crate::two_d::Lighting2d,
        camera: [f32; 2],
    ) {
        let mut lights: Vec<&([f32; 2], crate::two_d::Light2d)> = lighting
            .lights
            .iter()
            .filter(|(_, l)| l.radius > 0.0)
            .collect();
        if lights.len() > MAX_LIGHTS_2D {
            let distance = |at: [f32; 2]| (at[0] - camera[0]).powi(2) + (at[1] - camera[1]).powi(2);
            lights.sort_by(|a, b| distance(a.0).total_cmp(&distance(b.0)));
            lights.truncate(MAX_LIGHTS_2D);
        }
        let shadowed = lights.iter().filter(|(_, l)| l.shadows).count() as u32;
        if shadowed > self.mask_views.len() as u32 {
            let layers = shadowed.next_power_of_two().min(MAX_LIGHTS_2D as u32);
            (self.masks, self.mask_views) = mask_texture(device, layers);
            self.lights_group = Self::group(
                device,
                &self.lights_layout,
                &self.uniform,
                &self.masks,
                &self.mask_sampler,
            );
        }
        let mut uniform = Lights2dUniform {
            ambient: [
                lighting.ambient[0],
                lighting.ambient[1],
                lighting.ambient[2],
                lights.len() as f32,
            ],
            lights: [Light2dUniform::default(); MAX_LIGHTS_2D],
        };
        let mut triangles: Vec<[f32; 2]> = Vec::new();
        self.mask_draws.clear();
        for (slot, (origin, light)) in uniform.lights.iter_mut().zip(&lights) {
            let layer = match light.shadows {
                true => {
                    let first = triangles.len() as u32;
                    let polygon = ackee_2d::light::mask_polygon(
                        *origin,
                        light.radius,
                        light.penetration,
                        &lighting.occluders,
                    );
                    // A fan from the light, in the mask's own space: the light at its centre
                    // and its radius at its edges.
                    let local = |p: [f32; 2]| {
                        [
                            (p[0] - origin[0]) / light.radius,
                            (p[1] - origin[1]) / light.radius,
                        ]
                    };
                    for i in 0..polygon.len() {
                        let next = polygon[(i + 1) % polygon.len()];
                        triangles.extend([[0.0, 0.0], local(polygon[i]), local(next)]);
                    }
                    self.mask_draws.push(first..triangles.len() as u32);
                    (self.mask_draws.len() - 1) as f32
                }
                false => -1.0,
            };
            *slot = Light2dUniform {
                origin: [origin[0], origin[1], light.radius, light.intensity],
                color: [light.color[0], light.color[1], light.color[2], light.height],
                shadow: [layer, light.softness.max(0.0), 0.0, 0.0],
            };
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        if triangles.len() > self.mask_capacity {
            self.mask_capacity = triangles.len().next_power_of_two();
            self.mask_vertices = buffer(
                device,
                "ackee 2D light mask triangles",
                self.mask_capacity * size_of::<[f32; 2]>(),
            );
        }
        if !triangles.is_empty() {
            queue.write_buffer(&self.mask_vertices, 0, bytemuck::cast_slice(&triangles));
        }
        if self.vertices.len() > self.capacity {
            self.capacity = self.vertices.len().next_power_of_two();
            self.vertex_buffer = buffer(
                device,
                "ackee lit sprite vertices",
                self.capacity * size_of::<LitSpriteVertex>(),
            );
        }
        if !self.vertices.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&self.vertices));
        }
    }

    /// Draws each shadowed light's mask into its layer, cleared first.
    pub(crate) fn encode_masks(&self, encoder: &mut wgpu::CommandEncoder) {
        for (layer, triangles) in self.mask_draws.iter().enumerate() {
            let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee 2D light mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.mask_views[layer],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !triangles.is_empty() {
                pass.set_pipeline(&self.mask_pipeline);
                pass.set_vertex_buffer(0, self.mask_vertices.slice(..));
                pass.draw(triangles.clone(), 0..1);
            }
        }
    }
}

/// The emitters that have particles, blended ones back to front from the camera, then additive
/// ones (the order both particle paths draw in).
fn particle_order(emitters: &[ParticleEmitter], camera: Vec3) -> Vec<&ParticleEmitter> {
    let mut order: Vec<&ParticleEmitter> = emitters
        .iter()
        .filter(|e| !e.particles.is_empty())
        .collect();
    let distance = |e: &ParticleEmitter| {
        e.particles
            .first()
            .map_or(0.0, |p| e.position_of(p).distance_squared(camera))
    };
    order.sort_by(|a, b| {
        a.desc
            .additive
            .cmp(&b.desc.additive)
            .then(distance(b).total_cmp(&distance(a)))
    });
    order
}

/// The draw batches of the emitters in `order`: runs that share a texture and blending.
fn particle_batches(order: &[&ParticleEmitter]) -> Vec<ParticleBatch> {
    let mut batches: Vec<ParticleBatch> = Vec::new();
    let mut first = 0;
    for emitter in order {
        let range = first..first + emitter.particles.len() as u32;
        first = range.end;
        let texture = emitter
            .texture
            .map_or(OverlayTexture::SoftDot, OverlayTexture::Texture);
        match batches.last_mut() {
            Some(batch)
                if batch.texture == texture
                    && batch.additive == emitter.desc.additive
                    && batch.lit == emitter.desc.lit =>
            {
                batch.instances.end = range.end
            }
            _ => batches.push(ParticleBatch {
                texture,
                additive: emitter.desc.additive,
                lit: emitter.desc.lit,
                instances: range,
            }),
        }
    }
    batches
}

/// Particle instances built on the CPU (Downlevel tier).
pub(crate) fn build_particles(
    emitters: &[ParticleEmitter],
    camera: Vec3,
) -> (Vec<ParticleInstance>, Vec<ParticleBatch>) {
    let order = particle_order(emitters, camera);
    let instances: Vec<ParticleInstance> = order.iter().flat_map(|e| e.instances()).collect();
    (instances, particle_batches(&order))
}

/// What the compute pass needs to build the same instances (Full tier): every live particle's
/// birth state in draw order, and each emitter's parameters.
///
/// `thermal` is every entity's heat in a thermal frame ([`crate::thermal_view`]), whose particles are
/// coloured by how hot they are.
pub(crate) fn build_particle_states(
    emitters: &[ParticleEmitter],
    camera: Vec3,
    thermal: Option<&std::collections::HashMap<ackee_ecs::Entity, f32>>,
) -> ParticleUpload {
    let order = particle_order(emitters, camera);
    let states = order
        .iter()
        .enumerate()
        .flat_map(|(i, e)| e.states(i as u32))
        .collect();
    let mut curves: Vec<[f32; 4]> = Vec::new();
    let params = order
        .iter()
        .map(|e| {
            let heat = thermal.map(|heats| {
                let given = e.owner.and_then(|(owner, _)| heats.get(&owner).copied());
                let desc = &e.desc;
                let kelvin = desc.heat.or(given);
                move |color| {
                    crate::thermal_view::particle(color, desc.additive, desc.blocks_thermal, kelvin)
                }
            });
            let offset = e.curve_rows().map(|mut rows| {
                let at = curves.len() as u32;
                if let Some(heat) = &heat {
                    // The colours, then the sizes and turns.
                    let colors = rows.len() / 2;
                    for color in &mut rows[..colors] {
                        *color = heat(*color);
                    }
                }
                curves.extend(rows);
                at
            });
            let mut params = e.params(offset);
            if let Some(heat) = heat {
                params.color_start = heat(params.color_start);
                params.color_end = heat(params.color_end);
            }
            params
        })
        .collect();
    ParticleUpload {
        states,
        params,
        curves,
        owners: order.iter().map(|e| e.owner).collect(),
        collides: crate::particles::depth_collides(emitters),
        batches: particle_batches(&order),
    }
}

/// What the compute pass takes for a frame's particles.
pub(crate) struct ParticleUpload {
    pub(crate) states: Vec<ParticleState>,
    pub(crate) params: Vec<EmitterParams>,
    /// The baked curves of the emitters that have them, back to back.
    pub(crate) curves: Vec<[f32; 4]>,
    /// Which entity's emitter each emitter index is, for the depth hits (Phase 41c).
    pub(crate) owners: Vec<Option<(ackee_ecs::Entity, u32)>>,
    /// Whether any of them collides with the depth.
    pub(crate) collides: bool,
    pub(crate) batches: Vec<ParticleBatch>,
}

/// A soft round dot (white, alpha falling off to the edge) for untextured particles.
pub(crate) fn soft_dot_image() -> ackee_asset::ImageData {
    let size = 32u32;
    let rgba8 = (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let dx = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let falloff = (1.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let alpha = (falloff * falloff * 255.0).round() as u8;
            [255, 255, 255, alpha]
        })
        .collect();
    ackee_asset::ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_sort_by_layer_then_depth_and_batch_by_texture() {
        let tex = Handle::from_raw_parts(3, 1);
        let at = |z: f32| Mat4::from_translation(Vec3::new(0.0, 0.0, z));
        let mut sprites = vec![
            (
                at(0.0),
                Sprite {
                    layer: 1,
                    ..Default::default()
                },
            ),
            (
                at(5.0),
                Sprite {
                    texture: Some(tex),
                    ..Default::default()
                },
            ),
            (
                at(-5.0),
                Sprite {
                    texture: Some(tex),
                    ..Default::default()
                },
            ),
            (
                at(0.0),
                Sprite {
                    layer: -1,
                    flip_x: true,
                    ..Default::default()
                },
            ),
        ];
        let mut vertices: Vec<SpriteVertex> = Vec::new();
        let batches = build_sprites(&mut sprites, &mut [], &mut vertices);
        assert_eq!(vertices.len(), 24);
        assert_eq!(sprites[0].1.layer, -1);
        assert_eq!(sprites[1].0.w_axis.z, -5.0, "same layer: far (low z) first");
        let textures: Vec<OverlayTexture> = batches.iter().map(|b| b.texture).collect();
        assert_eq!(
            textures,
            [
                OverlayTexture::White,
                OverlayTexture::Texture(tex),
                OverlayTexture::White
            ]
        );
        assert_eq!(
            batches[1].vertices,
            6..18,
            "the two textured sprites share a batch"
        );
        // The flipped sprite's bottom-left corner samples the right edge.
        assert_eq!(vertices[0].uv, [1.0, 1.0]);
        assert_eq!(vertices[0].position, [-0.5, -0.5, 0.0]);
    }

    #[test]
    fn a_sprite_is_two_triangles_of_its_four_corners_and_the_memory_is_reused() {
        let matrix = Mat4::from_scale_rotation_translation(
            Vec3::new(1.7, 0.6, 1.0),
            ackee_core::math::Quat::from_rotation_z(0.41),
            Vec3::new(3.3, -1.9, 0.5),
        );
        let sprite = Sprite {
            size: [1.25, 0.75],
            anchor: [0.3, 0.6],
            uv_rect: [0.1, 0.2, 0.4, 0.9],
            ..Default::default()
        };
        let mut vertices: Vec<SpriteVertex> = Vec::new();
        build_sprites(&mut [(matrix, sprite)], &mut [], &mut vertices);
        // Each vertex transformed on its own, as the triangles list them.
        let ([w, h], [ax, ay]) = (sprite.size, sprite.anchor);
        let (x0, x1, y0, y1) = (-ax * w, (1.0 - ax) * w, -ay * h, (1.0 - ay) * h);
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        let expected: Vec<[f32; 3]> = [0, 1, 2, 0, 2, 3]
            .iter()
            .map(|&i| {
                let (x, y) = corners[i];
                matrix.transform_point3(Vec3::new(x, y, 0.0)).to_array()
            })
            .collect();
        let got: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
        assert_eq!(got, expected);
        let memory = vertices.as_ptr();
        let batches = build_sprites(&mut [(matrix, sprite)], &mut [], &mut vertices);
        assert_eq!((vertices.len(), batches.len()), (6, 1), "cleared first");
        assert_eq!(vertices.as_ptr(), memory, "the same memory");
    }

    #[test]
    fn meshes_sort_among_the_sprites_and_lit_vertices_carry_the_axes() {
        let tex = Handle::from_raw_parts(3, 1);
        let normal = Handle::from_raw_parts(4, 1);
        let mut sprites = vec![
            (
                Mat4::IDENTITY,
                Sprite {
                    layer: 0,
                    ..Default::default()
                },
            ),
            (
                Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2),
                Sprite {
                    layer: 2,
                    texture: Some(tex),
                    normal_map: Some(normal),
                    flip_x: true,
                    ..Default::default()
                },
            ),
        ];
        let mesh = crate::two_d::SpriteMesh {
            texture: Some(tex),
            color: [1.0; 4],
            layer: 1,
            positions: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let mut meshes = vec![(Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)), mesh)];
        // Plain: the mesh between the two sprites, and normal maps play no part.
        let mut plain: Vec<SpriteVertex> = Vec::new();
        let batches = build_sprites(&mut sprites, &mut meshes, &mut plain);
        assert_eq!(plain.len(), 6 + 3 + 6);
        assert_eq!(plain[6].position, [5.0, 0.0, 0.0]);
        assert_eq!(plain[7].uv, [1.0, 1.0]);
        let runs: Vec<(OverlayTexture, Option<Handle<GpuTexture>>, Range<u32>)> = batches
            .iter()
            .map(|b| (b.texture, b.normal, b.vertices.clone()))
            .collect();
        assert_eq!(
            runs,
            [
                (OverlayTexture::White, None, 0..6),
                (OverlayTexture::Texture(tex), None, 6..15),
            ]
        );
        // Lit: the normal-mapped sprite splits from the mesh, and its axes are its turned,
        // flipped x and y.
        let mut lit: Vec<LitSpriteVertex> = Vec::new();
        let batches = build_sprites(&mut sprites, &mut meshes, &mut lit);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[2].normal, Some(normal));
        assert_eq!(lit[0].axes, [0.0; 4], "no normal map, no axes");
        let a = lit[9].axes;
        assert!(
            (a[0] - 0.0).abs() < 1e-6 && (a[1] + 1.0).abs() < 1e-6,
            "{a:?}"
        );
        assert!(
            (a[2] + 1.0).abs() < 1e-6 && (a[3] - 0.0).abs() < 1e-6,
            "{a:?}"
        );
    }

    #[test]
    fn soft_dot_fades_to_the_edge() {
        let dot = soft_dot_image();
        assert!(dot.pixel(16, 16)[3] > 200);
        assert_eq!(dot.pixel(0, 0)[3], 0);
    }
}

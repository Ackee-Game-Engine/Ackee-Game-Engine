//! Sprites and particles: pipelines, and the per-frame vertex and instance data.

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

/// World-space vertices for sprites, sorted by layer and then back to front along Z, and
/// batched by texture, into `vertices` (cleared first, so a frame reuses the last one's
/// memory). With 2D lighting, each vertex's colour is multiplied by the light reaching it.
pub(crate) fn build_sprites(
    sprites: &mut [(Mat4, Sprite)],
    lighting: Option<&crate::two_d::Lighting2d>,
    vertices: &mut Vec<SpriteVertex>,
) -> Vec<SpriteBatch> {
    sprites.sort_by(|a, b| {
        a.1.layer
            .cmp(&b.1.layer)
            .then(a.0.w_axis.z.total_cmp(&b.0.w_axis.z))
    });
    vertices.clear();
    vertices.reserve(sprites.len() * 6);
    let mut batches: Vec<SpriteBatch> = Vec::new();
    for (matrix, sprite) in sprites.iter() {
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
        let corners = corners.map(|(x, y, u, v)| {
            let position = matrix.transform_point3(Vec3::new(x, y, 0.0));
            let color = match lighting {
                Some(lighting) => {
                    let light = lighting.at([position.x, position.y]);
                    [
                        sprite.color[0] * light[0],
                        sprite.color[1] * light[1],
                        sprite.color[2] * light[2],
                        sprite.color[3],
                    ]
                }
                None => sprite.color,
            };
            SpriteVertex {
                position: position.to_array(),
                uv: [u, v],
                color,
            }
        });
        let start = vertices.len() as u32;
        for i in [0, 1, 2, 0, 2, 3] {
            vertices.push(corners[i]);
        }
        let texture = sprite
            .texture
            .map_or(OverlayTexture::White, OverlayTexture::Texture);
        match batches.last_mut() {
            Some(batch) if batch.texture == texture => batch.vertices.end = vertices.len() as u32,
            _ => batches.push(SpriteBatch {
                texture,
                vertices: start..vertices.len() as u32,
            }),
        }
    }
    batches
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
pub(crate) fn build_particle_states(emitters: &[ParticleEmitter], camera: Vec3) -> ParticleUpload {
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
            let offset = e.curve_rows().map(|rows| {
                let at = curves.len() as u32;
                curves.extend(rows);
                at
            });
            e.params(offset)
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
        let mut vertices = Vec::new();
        let batches = build_sprites(&mut sprites, None, &mut vertices);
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
        let mut vertices = Vec::new();
        build_sprites(&mut [(matrix, sprite)], None, &mut vertices);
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
        let batches = build_sprites(&mut [(matrix, sprite)], None, &mut vertices);
        assert_eq!((vertices.len(), batches.len()), (6, 1), "cleared first");
        assert_eq!(vertices.as_ptr(), memory, "the same memory");
    }

    #[test]
    fn soft_dot_fades_to_the_edge() {
        let dot = soft_dot_image();
        assert!(dot.pixel(16, 16)[3] > 200);
        assert_eq!(dot.pixel(0, 0)[3], 0);
    }
}

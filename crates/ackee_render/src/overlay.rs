//! Sprites and particles: pipelines, and the per-frame vertex and instance data.

use std::borrow::Cow;
use std::ops::Range;

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::components::Sprite;
use crate::particles::{ParticleEmitter, ParticleInstance};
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
    pub(crate) instances: Range<u32>,
}

pub(crate) struct Overlay {
    pub(crate) sprite_pipeline: wgpu::RenderPipeline,
    pub(crate) particle_alpha_pipeline: wgpu::RenderPipeline,
    pub(crate) particle_additive_pipeline: wgpu::RenderPipeline,
    pub(crate) texture_layout: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) view_buffer: wgpu::Buffer,
    pub(crate) view_bind_group: wgpu::BindGroup,
    pub(crate) sprite_buffer: wgpu::Buffer,
    sprite_capacity: usize,
    pub(crate) particle_buffer: wgpu::Buffer,
    particle_capacity: usize,
}

impl Overlay {
    pub(crate) fn new(
        device: &wgpu::Device,
        hdr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        shader_source: &str,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee overlay shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader_source)),
        });
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee overlay view layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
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
        let pipeline = |label: &str,
                        entry: &str,
                        buffer: wgpu::VertexBufferLayout<'_>,
                        blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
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
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: hdr_format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sprite_layout = wgpu::VertexBufferLayout {
            array_stride: size_of::<SpriteVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4],
        };
        const PARTICLE_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x4];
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
        let particle_additive_pipeline = pipeline(
            "ackee additive particle pipeline",
            "vs_particle",
            particle_layout(),
            additive,
        );

        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee overlay view"),
            size: size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee overlay view bind group"),
            layout: &view_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });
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
            texture_layout,
            sampler,
            view_buffer,
            view_bind_group,
            sprite_buffer: buffer(
                device,
                "ackee sprite vertices",
                256 * size_of::<SpriteVertex>(),
            ),
            sprite_capacity: 256,
            particle_buffer: buffer(
                device,
                "ackee particle instances",
                256 * size_of::<ParticleInstance>(),
            ),
            particle_capacity: 256,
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
        if particles.len() > self.particle_capacity {
            self.particle_capacity = particles.len().next_power_of_two();
            self.particle_buffer = buffer(
                device,
                "ackee particle instances",
                self.particle_capacity * size_of::<ParticleInstance>(),
            );
        }
        if !sprites.is_empty() {
            queue.write_buffer(&self.sprite_buffer, 0, bytemuck::cast_slice(sprites));
        }
        if !particles.is_empty() {
            queue.write_buffer(&self.particle_buffer, 0, bytemuck::cast_slice(particles));
        }
    }
}

fn buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(1) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// World-space vertices for sprites, sorted by layer and then back to front along Z, and
/// batched by texture.
pub(crate) fn build_sprites(
    sprites: &mut [(Mat4, Sprite)],
) -> (Vec<SpriteVertex>, Vec<SpriteBatch>) {
    sprites.sort_by(|a, b| {
        a.1.layer
            .cmp(&b.1.layer)
            .then(a.0.w_axis.z.total_cmp(&b.0.w_axis.z))
    });
    let mut vertices = Vec::with_capacity(sprites.len() * 6);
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
        let start = vertices.len() as u32;
        for i in [0, 1, 2, 0, 2, 3] {
            let (x, y, u, v) = corners[i];
            vertices.push(SpriteVertex {
                position: matrix.transform_point3(Vec3::new(x, y, 0.0)).to_array(),
                uv: [u, v],
                color: sprite.color,
            });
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
    (vertices, batches)
}

/// Particle instances: blended emitters back to front from the camera, then additive ones.
pub(crate) fn build_particles(
    emitters: &[&ParticleEmitter],
    camera: Vec3,
) -> (Vec<ParticleInstance>, Vec<ParticleBatch>) {
    let mut order: Vec<&ParticleEmitter> = emitters
        .iter()
        .copied()
        .filter(|e| !e.particles.is_empty())
        .collect();
    let distance = |e: &ParticleEmitter| {
        e.particles
            .first()
            .map_or(0.0, |p| p.position.distance_squared(camera))
    };
    order.sort_by(|a, b| {
        a.desc
            .additive
            .cmp(&b.desc.additive)
            .then(distance(b).total_cmp(&distance(a)))
    });
    let mut instances = Vec::new();
    let mut batches: Vec<ParticleBatch> = Vec::new();
    for emitter in order {
        let start = instances.len() as u32;
        instances.extend(emitter.instances());
        let texture = emitter
            .texture
            .map_or(OverlayTexture::SoftDot, OverlayTexture::Texture);
        let range = start..instances.len() as u32;
        match batches.last_mut() {
            Some(batch) if batch.texture == texture && batch.additive == emitter.desc.additive => {
                batch.instances.end = range.end
            }
            _ => batches.push(ParticleBatch {
                texture,
                additive: emitter.desc.additive,
                instances: range,
            }),
        }
    }
    (instances, batches)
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
        let (vertices, batches) = build_sprites(&mut sprites);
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
    fn soft_dot_fades_to_the_edge() {
        let dot = soft_dot_image();
        assert!(dot.pixel(16, 16)[3] > 200);
        assert_eq!(dot.pixel(0, 0)[3], 0);
    }
}

//! Decals: a box that paints whatever surface is inside it.
//!
//! A bullet hole, a puddle, a scorch mark, a stencilled number on a crate. The alternative is
//! to author each of those into the surface it sits on, which means a texture per wall rather
//! than a texture per mark.
//!
//! Ackee shades forward, so a decal cannot be drawn after the fact into a buffer of surface
//! properties the way a deferred renderer would: by the time anything could be drawn over a
//! wall, the wall is already lit. So the decals come the other way round -- the forward shader
//! walks the frame's decals for each fragment, and the ones whose box contains it change its
//! base colour, roughness, metallic and normal before the lighting sees any of it. A box test
//! rejects in a handful of instructions and a scene has [`MAX_DECALS`] of them, so the loop is
//! cheap; hundreds would want the cluster grid, and that is where they would go.
//!
//! The Full tier's. The list is a uniform buffer -- a storage buffer would be the natural
//! shape for it and there is no room: the fragment stage is already at the Downlevel limit of
//! eight, and sixteen decals fit in a uniform with room over. The images are two array
//! textures, which the Downlevel tier has no sampled-texture budget to spare for either.

use ackee_core::math::Mat4;
use bytemuck::{Pod, Zeroable};

/// Decals a frame can carry.
pub const MAX_DECALS: usize = 16;
/// Distinct decal images a scene can have. Each one is a layer of two array textures.
pub const MAX_DECAL_IMAGES: usize = 16;
/// The side of a decal image. Anything finer is more than a mark on a wall needs, and anything
/// coarser shows its texels when the camera comes close.
pub const DECAL_IMAGE_SIZE: u32 = 256;

/// What a decal paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecalDesc {
    /// The colour it paints, times its image. The fourth component is how opaque it is before
    /// the image's own alpha.
    pub base_color: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    /// How strongly its normal map counts, from 0 (flat) to 1.
    pub normal_strength: f32,
    /// How much of the surface's base colour it replaces, and how much of its roughness and
    /// metallic. A wet patch changes the roughness and leaves the colour alone.
    pub color_blend: f32,
    pub surface_blend: f32,
    /// How far from facing the projector a surface may be and still take the decal, in
    /// degrees. Past ninety a decal would paint down the sides of everything it covers.
    pub angle_fade: f32,
    /// How far in from the box's faces the decal fades up, as a fraction of the box.
    pub edge_fade: f32,
    /// The image this decal uses, from [`crate::Renderer::decal_image`]. `None` paints its
    /// base colour over the whole box.
    pub image: Option<u32>,
}

impl Default for DecalDesc {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            roughness: 0.5,
            metallic: 0.0,
            normal_strength: 1.0,
            color_blend: 1.0,
            surface_blend: 1.0,
            angle_fade: 60.0,
            edge_fade: 0.1,
            image: None,
        }
    }
}

/// A decal, where its entity put it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedDecal {
    /// The projector's transform: the unit cube in its own space is the box it paints inside,
    /// and it projects down its own -Z.
    pub transform: Mat4,
    pub desc: DecalDesc,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct DecalUniform {
    world_to_local: [[f32; 4]; 4],
    colour: [f32; 4],
    surface: [f32; 4],
    blend: [f32; 4],
}

/// The frame's decal list and the images they paint.
pub(crate) struct DecalGpu {
    buffer: wgpu::Buffer,
    albedo: wgpu::TextureView,
    normal: wgpu::TextureView,
    albedo_texture: wgpu::Texture,
    normal_texture: wgpu::Texture,
    /// How many image layers are in use.
    images: usize,
}

impl DecalGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee decals"),
            size: (size_of::<DecalUniform>() * MAX_DECALS) as u64,
            // A uniform rather than a storage buffer: sixteen decals is under two kilobytes,
            // and the fragment stage is already at the eight storage buffers it is promised.
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let array = |label, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: DECAL_IMAGE_SIZE,
                    height: DECAL_IMAGE_SIZE,
                    depth_or_array_layers: MAX_DECAL_IMAGES as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let albedo_texture = array("ackee decal albedo", wgpu::TextureFormat::Rgba8UnormSrgb);
        let normal_texture = array("ackee decal normals", wgpu::TextureFormat::Rgba8Unorm);
        // Every layer starts transparent, and every normal starts flat, so a decal pointing at
        // a layer nothing wrote paints nothing rather than garbage.
        for layer in 0..MAX_DECAL_IMAGES {
            write_layer(queue, &albedo_texture, layer, [0, 0, 0, 0]);
            write_layer(queue, &normal_texture, layer, [128, 128, 255, 255]);
        }
        let view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        Self {
            albedo: view(&albedo_texture),
            normal: view(&normal_texture),
            buffer,
            albedo_texture,
            normal_texture,
            images: 0,
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    pub fn albedo(&self) -> &wgpu::TextureView {
        &self.albedo
    }

    pub fn normal(&self) -> &wgpu::TextureView {
        &self.normal
    }

    /// Uploads a decal image and gives back the layer it went into, or `None` once
    /// [`MAX_DECAL_IMAGES`] are in use. Both images are resampled to [`DECAL_IMAGE_SIZE`]
    /// square: an array texture has one size, and a decal is a mark on a wall rather than a
    /// texture budget.
    pub fn image(
        &mut self,
        queue: &wgpu::Queue,
        albedo: &ackee_asset::ImageData,
        normal: Option<&ackee_asset::ImageData>,
    ) -> Option<u32> {
        if self.images == MAX_DECAL_IMAGES {
            ackee_core::log::warn!(
                limit = MAX_DECAL_IMAGES,
                "too many decal images; this decal paints its base colour"
            );
            return None;
        }
        let layer = self.images;
        upload_layer(queue, &self.albedo_texture, layer, albedo);
        match normal {
            Some(normal) => upload_layer(queue, &self.normal_texture, layer, normal),
            None => write_layer(queue, &self.normal_texture, layer, [128, 128, 255, 255]),
        }
        self.images += 1;
        Some(layer as u32)
    }

    /// Writes the frame's decals and returns how many the shader should walk.
    pub fn prepare(&self, queue: &wgpu::Queue, decals: &[PlacedDecal]) -> u32 {
        let mut written = vec![DecalUniform::default(); MAX_DECALS];
        let count = decals.len().min(MAX_DECALS);
        for (slot, decal) in decals.iter().take(count).enumerate() {
            let desc = &decal.desc;
            written[slot] = DecalUniform {
                world_to_local: decal.transform.inverse().to_cols_array_2d(),
                colour: desc.base_color,
                surface: [
                    desc.roughness.clamp(0.0, 1.0),
                    desc.metallic.clamp(0.0, 1.0),
                    desc.normal_strength.clamp(0.0, 1.0),
                    desc.image.map_or(0.0, |layer| layer as f32 + 1.0),
                ],
                blend: [
                    desc.color_blend.clamp(0.0, 1.0),
                    desc.surface_blend.clamp(0.0, 1.0),
                    desc.angle_fade.clamp(0.0, 90.0).to_radians().cos(),
                    desc.edge_fade.clamp(0.0, 0.5),
                ],
            };
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&written));
        count as u32
    }
}

fn write_layer(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: usize, texel: [u8; 4]) {
    let size = DECAL_IMAGE_SIZE as usize;
    let pixels: Vec<u8> = texel
        .iter()
        .copied()
        .cycle()
        .take(size * size * 4)
        .collect();
    write_bytes(queue, texture, layer, &pixels);
}

fn upload_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: usize,
    image: &ackee_asset::ImageData,
) {
    let size = DECAL_IMAGE_SIZE;
    // Nearest resampling. A decal image is authored at the atlas size or near it, and a box
    // filter here would be one more thing to get wrong for a case that should not arise.
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let source_x = (x * image.width.max(1)) / size;
            let source_y = (y * image.height.max(1)) / size;
            let texel = image.pixel(
                source_x.min(image.width.saturating_sub(1)),
                source_y.min(image.height.saturating_sub(1)),
            );
            let at = ((y * size + x) * 4) as usize;
            pixels[at..at + 4].copy_from_slice(&texel);
        }
    }
    write_bytes(queue, texture, layer, &pixels);
}

fn write_bytes(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: usize, pixels: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer as u32,
            },
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(DECAL_IMAGE_SIZE * 4),
            rows_per_image: Some(DECAL_IMAGE_SIZE),
        },
        wgpu::Extent3d {
            width: DECAL_IMAGE_SIZE,
            height: DECAL_IMAGE_SIZE,
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_angle_fade_is_a_cosine_the_shader_can_compare_against() {
        let desc = DecalDesc {
            angle_fade: 60.0,
            ..Default::default()
        };
        let cosine = desc.angle_fade.to_radians().cos();
        assert!((cosine - 0.5).abs() < 1e-5, "{cosine}");
        // A decal that takes anything up to ninety degrees compares against zero, which is
        // every surface that faces the projector at all.
        let wide = DecalDesc {
            angle_fade: 90.0,
            ..Default::default()
        };
        assert!(wide.angle_fade.to_radians().cos().abs() < 1e-6);
    }
}

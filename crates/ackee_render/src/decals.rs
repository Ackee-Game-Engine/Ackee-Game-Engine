//! Decals: a box that paints whatever surface is inside it.
//!
//! A bullet hole, a puddle, a scorch mark, a stencilled number on a crate. The alternative is
//! to author each of those into the surface it sits on, which means a texture per wall rather
//! than a texture per mark.
//!
//! Ackee shades forward, so a decal cannot be drawn after the fact into a buffer of surface
//! properties the way a deferred renderer would: by the time anything could be drawn over a
//! wall, the wall is already lit. So the decals come the other way round -- the forward shader
//! walks the decals near each fragment, and the ones whose box contains it change its base
//! colour, roughness, metallic and normal before the lighting sees any of it. The terrain's
//! shader (`shaders/terrain.wgsl`) runs the same loop over the ground its layers have made,
//! with a tangent frame built from the ground's normal, since a height field has no vertex
//! tangents (Phase 35f).
//!
//! "Near" is the cluster grid's. A decal is binned into the clusters its bounding sphere
//! touches by the same compute pass, and the same test, that bins a point light
//! (`clustered/cull.wgsl`), and a fragment walks only its own cluster's list. The lists keep
//! the frame's order, so the decals a fragment blends and the order it blends them in are
//! exactly what walking every decal gave -- a decal missing from a list is one whose box could
//! not have held the fragment. The sphere is grown before it is binned by a couple of pixels'
//! worth at its distance ([`crate::clustered::CullMargin`]), because a fragment's position and
//! the box of the cluster it is looked up in are worked out by different arithmetic and a
//! decal lost at a tile's edge would show as a seam. An orthographic camera has no cluster grid
//! worth the name, and there the shader walks every decal as it always did.
//!
//! The Full tier's. The records ride in the clustered lights' storage buffer, after the
//! [`crate::clustered::FULL_LIGHTS`] lights, at the ninety-six bytes a light takes: the fragment
//! stage of the widest pipeline is already at the eight storage buffers it is promised, so a
//! buffer of their own would have cost one it does not have, and a uniform array -- what they
//! were when there were sixteen -- stops at a hundred and forty-odd in the sixteen kilobytes a
//! uniform binding is promised. The images are two array textures, which the Downlevel tier has
//! no sampled-texture budget to spare for either.
//!
//! Past [`MAX_DECALS`] the ones nearest the camera are kept, in the frame's order, and the
//! renderer says so once.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::clustered::{CullLight, CullMargin};

/// Decals a frame can carry.
///
/// Sixteen until Phase 25, when a decal was a uniform array walked by every fragment. Now that
/// each fragment walks only its cluster's list, what a decal costs is a record in a storage
/// buffer and a sphere test per cluster in the culling pass, so the cap is set where the lights'
/// is: a level's worth of bullet holes, scorch marks, grime and signage is hundreds in view and
/// a few thousand in all, where Unity's HDRP defaults to five hundred and twelve on screen and
/// Unreal's deferred decals have no fixed number. A fragment still blends at most
/// [`crate::clustered::FULL_DECALS_PER_CLUSTER`] of them, the first in the frame's order.
pub const MAX_DECALS: usize = 4096;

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

/// A decal as the shader reads it, in one light's worth of the lights buffer.
///
/// The world-to-projector matrix is kept as its first three rows: the fourth is never read,
/// since the shader only uses the `xyz` of what it transforms, and dropping it is what gets a
/// decal into ninety-six bytes. `decal_at` in `common/lighting.wgsl` puts the matrix back
/// together with the same values in the same places, so the arithmetic done on it is the
/// arithmetic the uniform array's full matrix had done.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default, Debug, PartialEq)]
pub(crate) struct DecalRecord {
    /// The world-to-local matrix's rows x, y and z: the projector's axes, and its offset.
    rows: [[f32; 4]; 3],
    colour: [f32; 4],
    surface: [f32; 4],
    blend: [f32; 4],
}

const _: () = assert!(size_of::<DecalRecord>() == crate::clustered::gpu::LIGHT_BYTES);

impl DecalRecord {
    fn new(decal: &PlacedDecal) -> Self {
        let desc = &decal.desc;
        let columns = decal.transform.inverse().to_cols_array_2d();
        Self {
            rows: std::array::from_fn(|row| std::array::from_fn(|column| columns[column][row])),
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
        }
    }
}

impl PlacedDecal {
    /// The sphere around the box it paints inside: its centre, and the farthest corner.
    pub(crate) fn bounds(&self) -> (Vec3, f32) {
        let centre = self.transform.transform_point3(Vec3::ZERO);
        let mut radius = 0.0f32;
        for corner in 0..8 {
            let sign = |bit: u32| if corner & bit == 0 { -1.0 } else { 1.0 };
            let offset = self
                .transform
                .transform_vector3(Vec3::new(sign(1), sign(2), sign(4)));
            radius = radius.max(offset.length());
        }
        (centre, radius)
    }
}

/// A frame's decals as the shader and the culling pass take them.
#[derive(Default)]
pub(crate) struct DecalFrame {
    /// One record per decal, in the frame's order.
    pub records: Vec<DecalRecord>,
    /// Their spheres, grown by the margin, in the same order; empty where they are not binned.
    pub spheres: Vec<CullLight>,
}

impl DecalFrame {
    /// Packs `decals` (at most [`MAX_DECALS`]; see [`DecalGpu::select`]) and, with a margin,
    /// the spheres the culling pass bins them by.
    pub fn new(
        decals: &[PlacedDecal],
        view: &Mat4,
        camera: Vec3,
        margin: Option<&CullMargin>,
    ) -> Self {
        let decals = &decals[..decals.len().min(MAX_DECALS)];
        Self {
            records: decals.iter().map(DecalRecord::new).collect(),
            spheres: margin.map_or_else(Vec::new, |margin| {
                decals
                    .iter()
                    .map(|decal| {
                        let (centre, radius) = decal.bounds();
                        margin.sphere(view, camera, centre, radius)
                    })
                    .collect()
            }),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.records)
    }

    /// How many decals the shader has.
    pub fn count(&self) -> u32 {
        self.records.len() as u32
    }
}

/// The images decals paint, as a frame binds them. The decals themselves ride in the clustered
/// lights' buffer.
pub(crate) struct DecalGpu {
    albedo: wgpu::TextureView,
    normal: wgpu::TextureView,
    /// Whether a frame has had more than [`MAX_DECALS`], which is said once.
    warned: bool,
}

/// The arrays decal images are uploaded into, a layer each: the assets half's (Phase 23, step
/// 3), since an upload hands the layer back at once. The frame's [`DecalGpu`] binds views of
/// the same textures.
pub(crate) struct DecalImages {
    albedo_texture: wgpu::Texture,
    normal_texture: wgpu::Texture,
    /// How many image layers are in use.
    images: usize,
}

impl DecalGpu {
    /// The frame's half and the uploads' half, over the same two arrays.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> (Self, DecalImages) {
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
        (
            Self {
                albedo: view(&albedo_texture),
                normal: view(&normal_texture),
                warned: false,
            },
            DecalImages {
                albedo_texture,
                normal_texture,
                images: 0,
            },
        )
    }

    /// The decals a frame keeps: all of them up to [`MAX_DECALS`], and past it the ones
    /// nearest the camera, in the frame's order. Says so the first time it happens.
    pub fn select<'a>(
        &mut self,
        decals: &'a [PlacedDecal],
        camera: Vec3,
    ) -> Cow<'a, [PlacedDecal]> {
        if decals.len() > MAX_DECALS && !self.warned {
            self.warned = true;
            ackee_core::log::warn!(
                decals = decals.len(),
                limit = MAX_DECALS,
                "more decals than a frame holds; the ones nearest the camera are kept"
            );
        }
        crate::clustered::nearest_kept(decals, MAX_DECALS, |decal| {
            let (centre, radius) = decal.bounds();
            (centre.distance(camera) - radius).max(0.0)
        })
    }

    pub fn albedo(&self) -> &wgpu::TextureView {
        &self.albedo
    }

    pub fn normal(&self) -> &wgpu::TextureView {
        &self.normal
    }
}

impl DecalImages {
    /// Uploads a decal image and gives back the layer it went into, or `None` once
    /// [`MAX_DECAL_IMAGES`] are in use. Both images are resampled to [`DECAL_IMAGE_SIZE`]
    /// square: an array texture has one size, and a decal is a mark on a wall rather than a
    /// texture budget. The frame is binding the arrays, so the layer's texels wait for it
    /// ([`GpuWrites`](crate::asset_changes::GpuWrites)).
    pub fn image(
        &mut self,
        writes: &mut crate::asset_changes::GpuWrites,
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
        writes.write_texture(
            layer_copy(&self.albedo_texture, layer),
            &resampled(albedo),
            LAYER_LAYOUT,
            LAYER_SIZE,
        );
        let normal = match normal {
            Some(normal) => resampled(normal),
            None => filled([128, 128, 255, 255]),
        };
        writes.write_texture(
            layer_copy(&self.normal_texture, layer),
            &normal,
            LAYER_LAYOUT,
            LAYER_SIZE,
        );
        self.images += 1;
        Some(layer as u32)
    }
}

/// Fills a layer with one texel, when the arrays are made and before any frame binds them.
fn write_layer(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: usize, texel: [u8; 4]) {
    queue.write_texture(
        layer_copy(texture, layer),
        &filled(texel),
        LAYER_LAYOUT,
        LAYER_SIZE,
    );
}

/// A whole layer of one texel.
fn filled(texel: [u8; 4]) -> Vec<u8> {
    let size = DECAL_IMAGE_SIZE as usize;
    texel
        .iter()
        .copied()
        .cycle()
        .take(size * size * 4)
        .collect()
}

/// An image resampled to a layer's size.
fn resampled(image: &ackee_asset::ImageData) -> Vec<u8> {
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
    pixels
}

/// Where a layer of one of the arrays is.
fn layer_copy(texture: &wgpu::Texture, layer: usize) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d {
            x: 0,
            y: 0,
            z: layer as u32,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

/// How a layer's texels are laid out, and how many there are.
const LAYER_LAYOUT: wgpu::TexelCopyBufferLayout = wgpu::TexelCopyBufferLayout {
    offset: 0,
    bytes_per_row: Some(DECAL_IMAGE_SIZE * 4),
    rows_per_image: Some(DECAL_IMAGE_SIZE),
};
const LAYER_SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: DECAL_IMAGE_SIZE,
    height: DECAL_IMAGE_SIZE,
    depth_or_array_layers: 1,
};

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

    fn placed(transform: Mat4) -> PlacedDecal {
        PlacedDecal {
            transform,
            desc: DecalDesc::default(),
        }
    }

    #[test]
    fn a_record_holds_the_matrix_rows_the_shader_rebuilds_it_from() {
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(0.5, 2.0, 1.5),
            ackee_core::math::Quat::from_rotation_y(0.7),
            Vec3::new(3.0, -1.0, 4.0),
        );
        let record = DecalRecord::new(&placed(transform));
        let inverse = transform.inverse();
        for (row, recorded) in record.rows.iter().enumerate().take(3) {
            assert_eq!(*recorded, inverse.row(row).to_array(), "row {row}");
        }
    }

    #[test]
    fn the_bounding_sphere_holds_every_corner_of_the_box() {
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(0.5, 2.0, 1.5),
            ackee_core::math::Quat::from_rotation_z(0.3),
            Vec3::new(3.0, -1.0, 4.0),
        );
        let (centre, radius) = placed(transform).bounds();
        assert!(centre.distance(Vec3::new(3.0, -1.0, 4.0)) < 1e-5);
        let half_diagonal = Vec3::new(0.5, 2.0, 1.5).length();
        assert!(
            (radius - half_diagonal).abs() < 1e-4,
            "{radius} {half_diagonal}"
        );
    }

    #[test]
    fn past_the_cap_the_nearest_decals_are_kept_in_their_order() {
        let decals: Vec<_> = (0..MAX_DECALS + 10)
            .map(|i| placed(Mat4::from_translation(Vec3::new(i as f32, 0.0, 0.0))))
            .collect();
        // Seen from the far end of the row, the first ten are the ones left out.
        let camera = Vec3::new((MAX_DECALS + 10) as f32, 0.0, 0.0);
        let kept = crate::clustered::nearest_kept(&decals, MAX_DECALS, |decal| {
            let (centre, radius) = decal.bounds();
            (centre.distance(camera) - radius).max(0.0)
        });
        assert_eq!(kept.len(), MAX_DECALS);
        assert_eq!(kept[0], decals[10]);
        assert_eq!(kept[MAX_DECALS - 1], decals[MAX_DECALS + 9]);
    }
}

//! Opacity micromaps for a model's masked primitives (Phase 28h): what
//! [`ackee_geometry::micromap`] bakes, read out of a [`ModelData`].
//!
//! A primitive is baked where its material is alpha tested (`alphaMode: MASK`) and it is drawn
//! as it is — not skinned and with no blendshapes, whose posed copies the ray scene refits every
//! frame and traces without micromaps. Its alpha is read at the level of the base colour map
//! the traced alpha test samples ([`AlphaPlane::level_for`]): from a cooked texture's own
//! levels, decoded as the GPU decodes them (BC7 is exact), or from the mip chain the renderer
//! makes of a plain image, made the same way — so the bake reads the very texels the shader
//! does.
//!
//! The UVs are the set the base colour map reads, as they are, without `KHR_texture_transform`:
//! the traced alpha test does not apply it either (a known gap, `docs/ROADMAP.md` 28h), and the
//! micromap has to agree with the alpha test, not with the raster.

use ackee_geometry::micromap::{
    AlphaPlane, BakeInput, BakeSettings, MaterialKey, MicromapFile, PrimitiveMicromap, bake,
    geometry_key,
};

use crate::mesh::{AlphaMode, ImageData, MeshData, ModelData};
use crate::texture::ColorSpace;
use crate::{CookedTexture, StreamedTexture, TextureData};

/// The alpha the traced test samples from a base colour map, and the map's size and levels as
/// the renderer uploads it.
pub fn alpha_plane(texture: &TextureData) -> (AlphaPlane, (u32, u32, u32)) {
    match texture {
        TextureData::Image(image) => image_plane(image),
        TextureData::Cooked(cooked) => cooked_plane(cooked),
        TextureData::Streamed(streamed) => streamed_plane(streamed),
    }
}

/// A texture cooked for streaming (Phase 28i): the level the alpha test samples is in its tail
/// wherever the texture streams at all (the tail keeps every level of 128 texels and under), so
/// it is read from there without the streamed levels; were it ever above the tail, the whole
/// texture is read.
fn streamed_plane(streamed: &StreamedTexture) -> (AlphaPlane, (u32, u32, u32)) {
    let levels = streamed.level_count() as u32;
    let level = AlphaPlane::level_for(levels) as usize;
    let decoded = match level.checked_sub(streamed.streamed()) {
        Some(in_tail) => streamed.tail_texture().decode_level(in_tail),
        None => match streamed.to_cooked() {
            Ok(cooked) => cooked.decode_level(level),
            Err(error) => {
                ackee_core::log::warn!(%error, "a streamed texture's levels are missing; its micromap reads its tail");
                streamed.tail_texture().decode_level(0)
            }
        },
    };
    (
        AlphaPlane::from_rgba8(decoded.width, decoded.height, &decoded.rgba8),
        (streamed.width, streamed.height, levels),
    )
}

fn image_plane(image: &ImageData) -> (AlphaPlane, (u32, u32, u32)) {
    // A base colour map is uploaded with its mip chain, made in sRGB (`TextureOptions::COLOR`).
    let chain = image.mip_chain(ColorSpace::Srgb);
    let levels = chain.len() as u32;
    let level = &chain[AlphaPlane::level_for(levels) as usize];
    (
        AlphaPlane::from_rgba8(level.width, level.height, &level.rgba8),
        (image.width, image.height, levels),
    )
}

fn cooked_plane(cooked: &CookedTexture) -> (AlphaPlane, (u32, u32, u32)) {
    let levels = cooked.levels.len() as u32;
    let level = cooked.decode_level(AlphaPlane::level_for(levels) as usize);
    (
        AlphaPlane::from_rgba8(level.width, level.height, &level.rgba8),
        (cooked.width, cooked.height, levels),
    )
}

/// The UV set the base colour map of a material reads on `mesh`: the second where it names
/// it and the mesh has one, the first otherwise (as the renderer fills the second from it).
fn uvs(mesh: &MeshData, uv_set: u32) -> &[[f32; 2]] {
    match uv_set == 1 && !mesh.uvs1.is_empty() {
        true => &mesh.uvs1,
        false => &mesh.uvs,
    }
}

/// Whether primitive `index` of `model` is one the ray scene can trace through a micromap.
pub fn is_masked_static(model: &ModelData, index: usize) -> bool {
    let Some(primitive) = model.primitives.get(index) else {
        return false;
    };
    let masked = primitive
        .material
        .and_then(|material| model.materials.get(material))
        .is_some_and(|material| material.alpha_mode == AlphaMode::Mask);
    masked
        && !primitive.mesh.is_skinned()
        && primitive.mesh.morph_targets.is_empty()
        && !primitive.mesh.indices.is_empty()
        && !primitive.mesh.uvs.is_empty()
}

/// The keys a bake of primitive `index` would carry: its material's and its geometry's. `None`
/// where the primitive is not [`is_masked_static`] or names an image the model does not have.
pub fn primitive_keys(
    model: &ModelData,
    index: usize,
) -> Option<(MaterialKey, u64, Option<AlphaPlane>)> {
    if !is_masked_static(model, index) {
        return None;
    }
    let primitive = &model.primitives[index];
    let material = &model.materials[primitive.material?];
    let (plane, size, uv_set) = match material.base_color_texture {
        Some(reference) => {
            let (plane, size) = alpha_plane(model.images.get(reference.image)?);
            (Some(plane), size, reference.uv_set)
        }
        None => (None, (0, 0, 0), 0),
    };
    let key = MaterialKey::new(
        plane.as_ref(),
        size,
        uv_set,
        material.alpha_cutoff,
        material.base_color_factor[3],
    );
    let geometry = geometry_key(uvs(&primitive.mesh, uv_set), &primitive.mesh.indices);
    Some((key, geometry, plane))
}

/// Bakes primitive `index` of `model`, where it is masked and static.
pub fn bake_primitive(
    model: &ModelData,
    index: usize,
    settings: &BakeSettings,
) -> Option<PrimitiveMicromap> {
    let (material, geometry, plane) = primitive_keys(model, index)?;
    let primitive = &model.primitives[index];
    let micromap = bake(
        &BakeInput {
            uvs: uvs(&primitive.mesh, material.uv_set),
            indices: &primitive.mesh.indices,
            alpha: plane.as_ref(),
            base_alpha: material.base_alpha,
            cutoff: material.cutoff,
        },
        settings,
    );
    Some(PrimitiveMicromap {
        primitive: index as u32,
        material,
        geometry,
        micromap,
    })
}

/// [`bake_model`] on the device asked for (Phase 57g): each masked primitive's micromap
/// with the GPU looking at its texels ([`crate::gpu_micromap::bake_on`]), the same bytes as the
/// CPU's.
pub fn bake_model_on(
    model: &ModelData,
    settings: &BakeSettings,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<(Option<MicromapFile>, ackee_gpu_jobs::Ran), String> {
    let mut file = MicromapFile::new(*settings);
    let mut ran = ackee_gpu_jobs::Ran::Cpu { reason: None };
    for index in 0..model.primitives.len() {
        let Some((material, geometry, plane)) = primitive_keys(model, index) else {
            continue;
        };
        let primitive = &model.primitives[index];
        let (micromap, on) = crate::gpu_micromap::bake_on(
            &BakeInput {
                uvs: uvs(&primitive.mesh, material.uv_set),
                indices: &primitive.mesh.indices,
                alpha: plane.as_ref(),
                base_alpha: material.base_alpha,
                cutoff: material.cutoff,
            },
            settings,
            device,
            verify,
        )?;
        if on.on_gpu() {
            ran = on;
        }
        file.primitives.push(PrimitiveMicromap {
            primitive: index as u32,
            material,
            geometry,
            micromap,
        });
    }
    Ok(((!file.primitives.is_empty()).then_some(file), ran))
}

/// Bakes every masked static primitive of `model`; `None` where it has none.
pub fn bake_model(model: &ModelData, settings: &BakeSettings) -> Option<MicromapFile> {
    let mut file = MicromapFile::new(*settings);
    for index in 0..model.primitives.len() {
        if let Some(primitive) = bake_primitive(model, index, settings) {
            file.primitives.push(primitive);
        }
    }
    (!file.primitives.is_empty()).then_some(file)
}

/// Whether the side-car's micromap of primitive `index` was baked from the model as it is now:
/// the same bake, the same triangles and UVs, the same material and the same texels. A
/// micromap that fails this is not used; the caller bakes again or traces without one.
pub fn still_valid(file: &MicromapFile, model: &ModelData, index: usize) -> bool {
    let Some(stored) = file.primitive(index as u32) else {
        return false;
    };
    file.is_current()
        && primitive_keys(model, index).is_some_and(|(material, geometry, _)| {
            material == stored.material && geometry == stored.geometry
        })
}

/// The cache key of a model's bake: everything [`bake_model`] reads, hashed — the bake's
/// version, the settings, and each masked primitive's keys (its triangles, UVs, material and
/// texels). Two models with the same key bake to the same bytes.
pub fn bake_key(model: &ModelData, settings: &BakeSettings) -> u64 {
    let mut hash = ackee_geometry::micromap::StableHash::default()
        .u32(ackee_geometry::micromap::BAKE_VERSION)
        .u32(u32::from(ackee_geometry::micromap::OMM_VERSION))
        .u32(settings.max_level)
        .f32(settings.unknown_share)
        .u64(settings.budget as u64);
    for index in 0..model.primitives.len() {
        if let Some((material, geometry, _)) = primitive_keys(model, index) {
            hash = hash.u32(index as u32).u64(material.hash).u64(geometry);
        }
    }
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{MaterialData, Primitive, TextureRef};

    fn leaf_model(alpha_mode: AlphaMode) -> ModelData {
        let mut rgba8 = Vec::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                let inside = (x as i32 - 32).pow(2) + (y as i32 - 32).pow(2) < 600;
                rgba8.extend_from_slice(&[40, 120, 40, if inside { 255 } else { 0 }]);
            }
        }
        let image = ImageData {
            width: 64,
            height: 64,
            rgba8,
        };
        ModelData {
            primitives: vec![Primitive::new(
                MeshData::plane(1.0, 1.0),
                Some(0),
                [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
            )],
            materials: vec![MaterialData {
                alpha_mode,
                alpha_cutoff: 0.5,
                base_color_texture: Some(TextureRef {
                    image: 0,
                    uv_set: 0,
                }),
                ..Default::default()
            }],
            images: vec![TextureData::Image(image)],
            ..Default::default()
        }
    }

    #[test]
    fn masked_primitives_are_baked_and_opaque_ones_are_not() {
        let settings = BakeSettings::default();
        let file = bake_model(&leaf_model(AlphaMode::Mask), &settings).unwrap();
        assert_eq!(file.primitives.len(), 1);
        // 64 texels has 7 levels; the shader samples the last, 1×1.
        assert_eq!(file.primitives[0].material.levels, 7);
        assert!(bake_model(&leaf_model(AlphaMode::Opaque), &settings).is_none());
    }

    #[test]
    fn a_side_car_is_valid_for_its_model_and_not_for_another() {
        let settings = BakeSettings::default();
        let model = leaf_model(AlphaMode::Mask);
        let file = bake_model(&model, &settings).unwrap();
        let read =
            ackee_geometry::micromap::decode(&ackee_geometry::micromap::encode(&file)).unwrap();
        assert!(still_valid(&read, &model, 0));
        let mut changed = model.clone();
        changed.materials[0].alpha_cutoff = 0.25;
        assert!(!still_valid(&read, &changed, 0));
        assert_ne!(bake_key(&model, &settings), bake_key(&changed, &settings));
        let mut moved = model.clone();
        moved.primitives[0].mesh.uvs[2] = [0.5, 0.5];
        assert!(!still_valid(&read, &moved, 0));
    }

    #[test]
    fn a_cooked_texture_is_read_at_its_own_level() {
        let model = leaf_model(AlphaMode::Mask);
        let mut cooked = model.clone();
        crate::cooked::cook_model_textures(&mut cooked, true);
        let (plane, size) = alpha_plane(&cooked.images[0]);
        assert_eq!(size, (64, 64, 7));
        assert_eq!((plane.width, plane.height), (1, 1));
    }
}

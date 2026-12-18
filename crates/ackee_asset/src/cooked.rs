//! Cooked models and textures: compact binary forms that load without glTF parsing, base64
//! decoding or PNG decompression.
//!
//! `ackee cook` replaces every `.gltf` / `.glb` in a pack with its cooked model under the same
//! name, and [`load_gltf`](crate::load_gltf) recognizes the magic. Floats are stored bit for
//! bit, so apart from the images [`cook_model_textures`] turns into [`CookedTexture`]s, a
//! cooked model is exactly the model the importer produced. Material textures become cooked
//! textures under their own names, which [`load_texture`](crate::load_texture) recognizes.

use glam::{Mat4, Quat, Vec3};

use crate::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, MorphChannel, Skeleton,
};
use crate::cooked_texture::{
    CookedTexture, MipSource, StreamedTexture, TextureData, TextureEncoding, TextureTarget,
    TextureUsage,
};
use crate::mesh::{
    AlphaMode, ImageData, MaterialData, MeshData, ModelData, MorphTarget, Primitive, TextureRef,
};
use crate::meshlets::{Meshlet, MeshletData};

pub const MODEL_MAGIC: &[u8; 8] = b"ACKMODEL";
/// Version 2 added tangents, the second UV set and the material maps; version 3 cooked
/// images; version 4 alpha modes and double-sided materials; version 5 meshlets; version 6
/// the glTF material extensions and their maps; version 7 characters: eight influences,
/// vertex colours, morph targets, cubic-spline and morph weight keys, material variants,
/// and quantized attributes (see [`quantize_character_meshes`]); version 8 unlit materials;
/// version 9 twelve influences and skin sections.
///
/// Version 9 is written only for a model that has one of those: a mesh with a third set of
/// influences, or one split into skin sections. Every other model is written as version 8,
/// byte for byte what Phase 24 wrote, and both are read. That keeps every cooked model that
/// already exists identical, while a reader from before Phase 25 still refuses a model it
/// cannot draw rather than drawing it wrong.
pub const MODEL_VERSION: u32 = 9;
/// The version of a model that uses nothing version 9 added.
pub const MODEL_VERSION_BASE: u32 = 8;

pub const TEXTURE_MAGIC: &[u8; 8] = b"ACKTEXTR";
/// Version 1 holds every level inline. Version 2 (Phase 28i, ADR 0068) is a streamed texture:
/// its tail inline and the size and content hash of each level above it, whose bytes are side
/// entries of the pack ([`StreamedTexture::level_name`]). A texture that does not stream is
/// still written as version 1, byte for byte what it always was, and both are read.
pub const TEXTURE_VERSION: u32 = 1;
/// The version of a streamed texture.
pub const STREAMED_TEXTURE_VERSION: u32 = 2;

pub const LIGHT_PROBES_MAGIC: &[u8; 8] = b"ACKPROBE";
pub const LIGHT_PROBES_VERSION: u32 = 1;

pub const HULL_MAGIC: &[u8; 8] = b"ACKHULL\0";
pub const HULL_VERSION: u32 = 1;

/// The pack name of the convex hull cooked for a model: the model's name plus `.hull`.
pub fn hull_name(model: &std::path::Path) -> std::path::PathBuf {
    let mut name = model.as_os_str().to_owned();
    name.push(".hull");
    name.into()
}

/// Serializes the corners of a convex hull (for `ConvexHull` colliders).
pub fn encode_hull(points: &[[f32; 3]]) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(HULL_MAGIC);
    w.u32(HULL_VERSION);
    w.u32(points.len() as u32);
    points.iter().for_each(|p| w.f32s(p));
    w.0
}

/// Deserializes a hull written by [`encode_hull`].
pub fn decode_hull(bytes: &[u8]) -> Result<Vec<[f32; 3]>, String> {
    let mut r = Reader(bytes);
    if r.take(8)? != HULL_MAGIC {
        return Err("not a cooked convex hull".into());
    }
    let version = r.u32()?;
    if version != HULL_VERSION {
        return Err(format!(
            "convex hull version {version} is not supported (expected {HULL_VERSION}); cook the game again"
        ));
    }
    let count = r.u32()? as usize;
    if count * 12 != r.0.len() {
        return Err("convex hull is truncated or has trailing bytes".into());
    }
    (0..count).map(|_| r.f32s()).collect()
}

pub fn is_light_probes(bytes: &[u8]) -> bool {
    bytes.starts_with(LIGHT_PROBES_MAGIC)
}

/// Serializes a baked light probe volume.
pub fn encode_light_probes(volume: &crate::probes::ProbeVolumeData) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(LIGHT_PROBES_MAGIC);
    w.u32(LIGHT_PROBES_VERSION);
    w.f32s(&volume.min);
    w.f32s(&volume.max);
    volume.counts.iter().for_each(|&c| w.u32(c));
    for probe in &volume.probes {
        probe.sh.iter().for_each(|c| w.f32s(c));
        w.f32(probe.distance);
        w.f32(probe.validity);
    }
    w.0
}

/// Deserializes a light probe volume written by [`encode_light_probes`].
pub fn decode_light_probes(bytes: &[u8]) -> Result<crate::probes::ProbeVolumeData, String> {
    use crate::probes::{MAX_PROBES_PER_AXIS, Probe, ProbeVolumeData};
    let mut r = Reader(bytes);
    if r.take(8)? != LIGHT_PROBES_MAGIC {
        return Err("not a light probe volume".into());
    }
    let version = r.u32()?;
    if version != LIGHT_PROBES_VERSION {
        return Err(format!(
            "light probe volume version {version} is not supported (expected {LIGHT_PROBES_VERSION}); bake the lighting again"
        ));
    }
    let min = r.f32s()?;
    let max = r.f32s()?;
    let counts = [r.u32()?, r.u32()?, r.u32()?];
    if counts
        .iter()
        .any(|&c| !(2..=MAX_PROBES_PER_AXIS).contains(&c))
    {
        return Err(format!("light probe counts {counts:?} are out of range"));
    }
    let count = ProbeVolumeData::probe_count(counts);
    if count * 56 != r.0.len() {
        return Err("light probe volume is truncated or has trailing bytes".into());
    }
    let mut probes = Vec::with_capacity(count);
    for _ in 0..count {
        let sh = [r.f32s()?, r.f32s()?, r.f32s()?, r.f32s()?];
        probes.push(Probe {
            sh,
            distance: r.f32()?,
            validity: r.f32()?,
        });
    }
    Ok(ProbeVolumeData {
        min,
        max,
        counts,
        probes,
    })
}

pub const SKY_EXPOSURE_MAGIC: &[u8; 8] = b"ACKEXPO\0";
pub const SKY_EXPOSURE_VERSION: u32 = 1;

/// The file a terrain's baked sky exposure goes in: the manifest's name with `.terrain.ron`
/// replaced by `.expo`, so `terrain/island.terrain.ron` gets `terrain/island.expo`.
///
/// Here rather than in `ackee_terrain` because the format is this crate's, and the suffix is
/// the only thing either crate needs to agree on.
pub const SKY_EXPOSURE_EXTENSION: &str = "expo";

/// The sky-exposure side-car of a terrain manifest, by pack name or path (see
/// [`SKY_EXPOSURE_EXTENSION`]). A name that is not a manifest simply gains the extension.
pub fn sky_exposure_name(manifest: &str) -> String {
    let stem = manifest.strip_suffix(".terrain.ron").unwrap_or(manifest);
    format!("{stem}.{SKY_EXPOSURE_EXTENSION}")
}

pub fn is_sky_exposure(bytes: &[u8]) -> bool {
    bytes.starts_with(SKY_EXPOSURE_MAGIC)
}

/// Serializes a baked sky-exposure map.
///
/// The header is the magic, the version, the world-space corner of cell (0, 0), the cell size
/// in metres and the cell counts along X and Z; then the exposure bytes row by row from −Z,
/// then the puddle bytes in the same order. Two planes rather than interleaved pairs because
/// the pack compresses each of them far better on its own, and because a reader that wants
/// only the exposure reads one contiguous run.
pub fn encode_sky_exposure(map: &crate::sky_exposure::SkyExposure) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(SKY_EXPOSURE_MAGIC);
    w.u32(SKY_EXPOSURE_VERSION);
    w.f32s(&map.origin);
    w.f32(map.cell_size);
    w.u32(map.size.0);
    w.u32(map.size.1);
    w.0.extend_from_slice(&map.exposure);
    w.0.extend_from_slice(&map.puddle);
    w.0
}

/// Deserializes a sky-exposure map written by [`encode_sky_exposure`].
pub fn decode_sky_exposure(bytes: &[u8]) -> Result<crate::sky_exposure::SkyExposure, String> {
    use crate::sky_exposure::{MAX_SKY_EXPOSURE_CELLS, SkyExposure};
    let mut r = Reader(bytes);
    if r.take(8)? != SKY_EXPOSURE_MAGIC {
        return Err("not a sky-exposure map".into());
    }
    let version = r.u32()?;
    if version != SKY_EXPOSURE_VERSION {
        return Err(format!(
            "sky-exposure version {version} is not supported (expected {SKY_EXPOSURE_VERSION}); cook the game again"
        ));
    }
    let origin = r.f32s()?;
    let cell_size = r.f32()?;
    let size = (r.u32()?, r.u32()?);
    if size.0 > MAX_SKY_EXPOSURE_CELLS || size.1 > MAX_SKY_EXPOSURE_CELLS {
        return Err(format!(
            "a sky-exposure map is at most {MAX_SKY_EXPOSURE_CELLS} cells a side, not {} × {}",
            size.0, size.1
        ));
    }
    let cells = size.0 as usize * size.1 as usize;
    if r.0.len() != cells * 2 {
        return Err("sky-exposure map is truncated or has trailing bytes".into());
    }
    let map = SkyExposure {
        origin,
        cell_size,
        size,
        exposure: r.take(cells)?.to_vec(),
        puddle: r.take(cells)?.to_vec(),
    };
    map.validate()?;
    Ok(map)
}

pub const ENVIRONMENT_MAGIC: &[u8; 8] = b"ACKENVMP";
pub const ENVIRONMENT_VERSION: u32 = 1;

pub fn is_cooked_environment(bytes: &[u8]) -> bool {
    bytes.starts_with(ENVIRONMENT_MAGIC)
}

/// Serializes cooked image-based lighting.
pub fn encode_environment(environment: &crate::environment::Environment) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(ENVIRONMENT_MAGIC);
    w.u32(ENVIRONMENT_VERSION);
    let cube = |w: &mut Writer, cube: &crate::environment::CubeMap| {
        w.u32(cube.size);
        cube.texels.iter().for_each(|t| w.f32s(t));
    };
    cube(&mut w, &environment.skybox);
    w.len(environment.specular.len());
    for mip in &environment.specular {
        cube(&mut w, mip);
    }
    environment.irradiance.iter().for_each(|c| w.f32s(c));
    w.0
}

/// Deserializes image-based lighting written by [`encode_environment`].
pub fn decode_environment(bytes: &[u8]) -> Result<crate::environment::Environment, String> {
    let mut r = Reader(bytes);
    if r.take(8)? != ENVIRONMENT_MAGIC {
        return Err("not a cooked environment".into());
    }
    let version = r.u32()?;
    if version != ENVIRONMENT_VERSION {
        return Err(format!(
            "cooked environment version {version} is not supported (expected {ENVIRONMENT_VERSION}); cook the assets again"
        ));
    }
    let cube = |r: &mut Reader<'_>| -> Result<crate::environment::CubeMap, String> {
        let size = r.u32()?;
        let count = 6 * size as usize * size as usize;
        if count * 12 > r.0.len() {
            return Err("cooked environment is truncated".into());
        }
        let texels = (0..count).map(|_| r.f32s()).collect::<Result<_, _>>()?;
        Ok(crate::environment::CubeMap { size, texels })
    };
    let skybox = cube(&mut r)?;
    let specular = r.vec(cube)?;
    let mut irradiance = [[0.0; 3]; 9];
    for coefficient in &mut irradiance {
        *coefficient = r.f32s()?;
    }
    if !r.0.is_empty() {
        return Err("trailing bytes after the environment".into());
    }
    Ok(crate::environment::Environment {
        skybox,
        specular,
        irradiance,
    })
}

pub const SKY_MAGIC: &[u8; 8] = b"ACKSKYMP";
pub const SKY_VERSION: u32 = 1;

/// Whether the bytes are a cooked sky asset ([`encode_sky`]).
pub fn is_cooked_sky(bytes: &[u8]) -> bool {
    bytes.starts_with(SKY_MAGIC)
}

/// Serializes a cooked sky asset (Phase 50): its lighting, its backdrop (BC6H or half floats,
/// with every mip), its sun and what it does to the scene's sun light, its tint and its
/// ground. A plain image keeps [`encode_environment`]'s format, so a pack cooked before sky
/// assets loads as it did.
pub fn encode_sky(sky: &crate::sky::CookedSky) -> Vec<u8> {
    use crate::sky::{GroundShape, SkyLight};
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(SKY_MAGIC);
    w.u32(SKY_VERSION);
    w.bytes(&encode_environment(&sky.environment));
    w.f32(sky.scale);
    let sun = |w: &mut Writer, sun: &crate::sky::SkySun| {
        w.f32s(&sun.direction.to_array());
        w.f32s(&sun.color.to_array());
        w.f32(sun.illuminance);
    };
    match &sky.sun {
        Some(s) => {
            w.u8(1);
            sun(&mut w, s);
        }
        None => w.u8(0),
    }
    match &sky.light {
        SkyLight::Untouched => w.u8(0),
        SkyLight::Sun(s) => {
            w.u8(1);
            sun(&mut w, s);
        }
        SkyLight::Dark => w.u8(2),
    }
    w.f32s(&sky.tint);
    match &sky.ground {
        Some(ground) => {
            w.u8(1);
            w.u8(match ground.shape {
                GroundShape::Dome => 0,
                GroundShape::Cylinder => 1,
            });
            w.f32(ground.radius);
            w.f32(ground.capture_height);
            w.f32s(&ground.origin);
            w.f32(ground.blend);
            w.f32(ground.shadows);
        }
        None => w.u8(0),
    }
    match &sky.backdrop {
        Some(backdrop) => {
            w.u8(1);
            w.len(backdrop.faces.len());
            backdrop.faces.iter().for_each(|face| w.texture(face));
        }
        None => w.u8(0),
    }
    w.0
}

/// Deserializes a sky written by [`encode_sky`].
pub fn decode_sky(bytes: &[u8]) -> Result<crate::sky::CookedSky, String> {
    use crate::sky::{Backdrop, CookedSky, GroundShape, SkyGround, SkyLight, SkySun};
    let mut r = Reader(bytes);
    if r.take(8)? != SKY_MAGIC {
        return Err("not a cooked sky".into());
    }
    let version = r.u32()?;
    if version != SKY_VERSION {
        return Err(format!(
            "cooked sky version {version} is not supported (expected {SKY_VERSION}); cook the assets again"
        ));
    }
    let environment = decode_environment(r.bytes()?)?;
    let scale = r.f32()?;
    let sun = |r: &mut Reader<'_>| -> Result<SkySun, String> {
        Ok(SkySun {
            direction: Vec3::from(r.f32s::<3>()?),
            color: Vec3::from(r.f32s::<3>()?),
            illuminance: r.f32()?,
        })
    };
    let found = match r.u8()? {
        0 => None,
        _ => Some(sun(&mut r)?),
    };
    let light = match r.u8()? {
        0 => SkyLight::Untouched,
        1 => SkyLight::Sun(sun(&mut r)?),
        2 => SkyLight::Dark,
        other => return Err(format!("unknown sky light {other}")),
    };
    let tint = r.f32s::<3>()?;
    let ground = match r.u8()? {
        0 => None,
        _ => Some(SkyGround {
            shape: match r.u8()? {
                0 => GroundShape::Dome,
                1 => GroundShape::Cylinder,
                other => return Err(format!("unknown ground shape {other}")),
            },
            radius: r.f32()?,
            capture_height: r.f32()?,
            origin: r.f32s::<3>()?,
            blend: r.f32()?,
            shadows: r.f32()?,
        }),
    };
    let backdrop = match r.u8()? {
        0 => None,
        _ => {
            let backdrop = Backdrop {
                faces: r.vec(Reader::texture)?,
            };
            backdrop.validate()?;
            Some(backdrop)
        }
    };
    if !r.0.is_empty() {
        return Err("trailing bytes after the sky".into());
    }
    Ok(CookedSky {
        environment,
        backdrop,
        scale,
        sun: found,
        light,
        tint,
        ground,
    })
}

pub fn is_cooked_model(bytes: &[u8]) -> bool {
    bytes.starts_with(MODEL_MAGIC)
}

pub fn is_cooked_texture(bytes: &[u8]) -> bool {
    bytes.starts_with(TEXTURE_MAGIC)
}

/// Replaces the images the model's materials use with cooked textures (see
/// [`CookedTexture::cook`]). Images no material uses stay as they are.
pub fn cook_model_textures(model: &mut ModelData, target: impl Into<TextureTarget>) {
    cook_model_textures_on(model, target, ackee_gpu_jobs::ToolDevice::Cpu, false)
        .expect("the CPU's cook cannot fail");
}

/// [`cook_model_textures`] on the device asked for, as [`CookedTexture::cook_source_on`].
pub fn cook_model_textures_on(
    model: &mut ModelData,
    target: impl Into<TextureTarget>,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<(), String> {
    let target = target.into();
    let usages = model_image_usages(model);
    for (image, usage) in model.images.iter_mut().zip(usages) {
        if let (TextureData::Image(source), true) = (&*image, usage.is_material()) {
            *image =
                TextureData::Cooked(cook_model_image_on(source, usage, target, device, verify)?);
        }
    }
    Ok(())
}

/// What each of the model's images is cooked for: the union of the slots its materials sample
/// it in (base colour and emission are colour, normals are normals, the rest data). An image
/// no material samples has no usage, and is not cooked.
pub fn model_image_usages(model: &ModelData) -> Vec<TextureUsage> {
    let mut usages = vec![TextureUsage::default(); model.images.len()];
    for material in &model.materials {
        let color = TextureUsage {
            color: true,
            ..Default::default()
        };
        let normal = TextureUsage {
            normal: true,
            ..Default::default()
        };
        let data = TextureUsage {
            data: true,
            ..Default::default()
        };
        for (texture, usage) in [
            (material.base_color_texture, color),
            (material.emissive_texture, color),
            (material.normal_texture, normal),
            (material.metallic_roughness_texture, data),
            (material.occlusion_texture, data),
        ] {
            if let Some(slot) = texture.and_then(|t| usages.get_mut(t.image)) {
                *slot = slot.merge(usage);
            }
        }
    }
    usages
}

/// One of a model's images cooked for `usage`, as [`cook_model_textures_on`] cooks each: what a
/// cook that has already cooked the same file for the same usage can use again (ADR 0161).
pub fn cook_model_image_on(
    source: &ImageData,
    usage: TextureUsage,
    target: impl Into<TextureTarget>,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<CookedTexture, String> {
    let target = target.into();
    Ok(match device {
        ackee_gpu_jobs::ToolDevice::Cpu if !verify => CookedTexture::cook(source, usage, target),
        // With the default processing an eight-bit source cooks as `cook` does.
        _ => {
            CookedTexture::cook_source_on(
                &crate::SourceImage::from(source.clone()),
                usage,
                &crate::TextureProcessing::default(),
                target,
                device,
                verify,
            )?
            .0
        }
    })
}

/// Splits the model's cooked images for streaming (Phase 28i): each one at least `min_size`
/// on its larger side becomes a [`StreamedTexture`] with its top levels in memory, and the
/// side entries the cook writes for them are returned, named from the model's pack name
/// `model_name` ([`model_image_base`]). An image too small to stream stays as it was.
pub fn stream_model_images(
    model: &mut ModelData,
    model_name: &str,
    min_size: u32,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut side = Vec::new();
    for (index, image) in model.images.iter_mut().enumerate() {
        let TextureData::Cooked(texture) = &*image else {
            continue;
        };
        let Some(streamed) = StreamedTexture::from_cooked(texture, min_size) else {
            continue;
        };
        side.extend(streamed_side_entries(
            &streamed,
            &model_image_base(model_name, index),
        )?);
        *image = TextureData::Streamed(streamed);
    }
    Ok(side)
}

/// Snaps the attributes of the model's character meshes -- the ones with morph targets or
/// eight influences, whose size is what quantizing is for -- onto the grids the cooked format
/// stores in 16 bits: normals, tangents and morph deltas as signed fractions (the deltas
/// scaled by each target's largest), weights as unsigned ones. Positions and texture
/// coordinates stay as they are: collision, parity and tiling all read them exactly.
///
/// This is where the precision is given up, once and visibly. [`encode_model`] stays
/// lossless: it writes a mesh's attributes in 16 bits only when every value already sits on
/// the grid, so whatever goes in comes out bit for bit, quantized or not.
pub fn quantize_character_meshes(model: &mut ModelData) {
    for primitive in &mut model.primitives {
        let mesh = &mut primitive.mesh;
        if mesh.morph_targets.is_empty() && !mesh.has_eight_influences() {
            continue;
        }
        let snorm = |v: &mut f32| *v = from_snorm16(to_snorm16(*v));
        let unorm = |v: &mut f32| *v = from_unorm16(to_unorm16(*v));
        mesh.normals.iter_mut().flatten().for_each(snorm);
        mesh.tangents.iter_mut().flatten().for_each(snorm);
        mesh.weights.iter_mut().flatten().for_each(unorm);
        mesh.weights1.iter_mut().flatten().for_each(unorm);
        mesh.weights2.iter_mut().flatten().for_each(unorm);
        for target in &mut mesh.morph_targets {
            for deltas in [
                &mut target.positions,
                &mut target.normals,
                &mut target.tangents,
            ] {
                let scale = delta_scale(deltas);
                for v in deltas.iter_mut().flatten() {
                    *v = from_scaled16(to_scaled16(*v, scale), scale);
                }
            }
        }
    }
}

fn to_snorm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn from_snorm16(q: i16) -> f32 {
    f32::from(q) / 32767.0
}

fn to_unorm16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn from_unorm16(q: u16) -> f32 {
    f32::from(q) / 65535.0
}

/// The largest component of a delta list: what its 16-bit values are fractions of.
fn delta_scale(deltas: &[[f32; 3]]) -> f32 {
    deltas.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()))
}

fn to_scaled16(v: f32, scale: f32) -> i16 {
    if scale > 0.0 {
        to_snorm16(v / scale)
    } else {
        0
    }
}

fn from_scaled16(q: i16, scale: f32) -> f32 {
    from_snorm16(q) * scale
}

/// The 16-bit form of a list of vectors, if every component sits exactly on the grid.
fn on_grid<const N: usize, Q: Copy + Default>(
    values: &[[f32; N]],
    to: impl Fn(f32) -> Q,
    from: impl Fn(Q) -> f32,
) -> Option<Vec<[Q; N]>> {
    values
        .iter()
        .map(|v| {
            let mut out = [Q::default(); N];
            for (slot, &component) in out.iter_mut().zip(v) {
                let q = to(component);
                if from(q).to_bits() != component.to_bits() {
                    return None;
                }
                *slot = q;
            }
            Some(out)
        })
        .collect()
}

/// A mesh's attributes in 16 bits, where all of them are on the grid.
struct QuantizedMesh {
    normals: Vec<[i16; 3]>,
    tangents: Vec<[i16; 4]>,
    weights: Vec<[u16; 4]>,
    weights1: Vec<[u16; 4]>,
    weights2: Vec<[u16; 4]>,
    /// Per target: positions, normals and tangents, each with its scale.
    targets: Vec<[(f32, Vec<[i16; 3]>); 3]>,
}

impl QuantizedMesh {
    fn of(mesh: &MeshData) -> Option<Self> {
        // Meshes that were never quantized fail on their first normal, so asking is cheap.
        let normals = on_grid(&mesh.normals, to_snorm16, from_snorm16)?;
        let tangents = on_grid(&mesh.tangents, to_snorm16, from_snorm16)?;
        let weights = on_grid(&mesh.weights, to_unorm16, from_unorm16)?;
        let weights1 = on_grid(&mesh.weights1, to_unorm16, from_unorm16)?;
        let weights2 = on_grid(&mesh.weights2, to_unorm16, from_unorm16)?;
        let targets = mesh
            .morph_targets
            .iter()
            .map(|target| {
                let list = |deltas: &[[f32; 3]]| {
                    let scale = delta_scale(deltas);
                    on_grid(
                        deltas,
                        |v| to_scaled16(v, scale),
                        |q| from_scaled16(q, scale),
                    )
                    .map(|q| (scale, q))
                };
                Some([
                    list(&target.positions)?,
                    list(&target.normals)?,
                    list(&target.tangents)?,
                ])
            })
            .collect::<Option<_>>()?;
        Some(Self {
            normals,
            tangents,
            weights,
            weights1,
            weights2,
            targets,
        })
    }
}

/// Serializes a cooked texture.
pub fn encode_texture(texture: &CookedTexture) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(TEXTURE_MAGIC);
    w.u32(TEXTURE_VERSION);
    w.texture(texture);
    w.0
}

/// Serializes a streamed texture's header and tail (version 2). Its streamed levels are not
/// in it: they are the side entries [`streamed_side_entries`] lists.
pub fn encode_streamed_texture(texture: &StreamedTexture) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(TEXTURE_MAGIC);
    w.u32(STREAMED_TEXTURE_VERSION);
    w.streamed_texture(texture);
    w.0
}

/// The side entries a streamed texture's levels are stored in, named from `base` (the
/// texture's own pack name, or `<model>.i<image>` for an image cooked into a model), level 0
/// first. The texture's levels must be readable, as [`StreamedTexture::from_cooked`] leaves
/// them in memory.
pub fn streamed_side_entries(
    texture: &StreamedTexture,
    base: &str,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    (0..texture.streamed())
        .map(|level| {
            Ok((
                StreamedTexture::level_name(base, level),
                texture.read_level(level)?,
            ))
        })
        .collect()
}

/// The side-entry base of an image cooked into the model `model`.
pub fn model_image_base(model: &str, image: usize) -> String {
    format!("{model}.i{image}")
}

/// Deserializes a texture written by [`encode_texture`] (version 1). A streamed texture
/// (version 2) is refused here, because its levels are elsewhere: [`decode_texture_data`]
/// reads both.
pub fn decode_texture(bytes: &[u8]) -> Result<CookedTexture, String> {
    match decode_texture_data(bytes, "")? {
        TextureData::Cooked(texture) => Ok(texture),
        _ => Err("a streamed texture has its levels in side entries; decode it by name".into()),
    }
}

/// Deserializes a cooked texture of either version: version 1 as a [`CookedTexture`],
/// version 2 as a [`StreamedTexture`] whose streamed levels are read from the side entries of
/// the pack name `name` (the name the texture itself was read by).
pub fn decode_texture_data(bytes: &[u8], name: &str) -> Result<TextureData, String> {
    let mut r = Reader(bytes);
    if r.take(8)? != TEXTURE_MAGIC {
        return Err("not a cooked texture".into());
    }
    let version = r.u32()?;
    let texture = match version {
        TEXTURE_VERSION => TextureData::Cooked(r.texture()?),
        STREAMED_TEXTURE_VERSION => TextureData::Streamed(r.streamed_texture(name)?),
        _ => {
            return Err(format!(
                "cooked texture version {version} is not supported (expected {TEXTURE_VERSION} or {STREAMED_TEXTURE_VERSION}); cook the assets again"
            ));
        }
    };
    if !r.0.is_empty() {
        return Err("trailing bytes after the texture".into());
    }
    Ok(texture)
}

/// Serializes a model.
pub fn encode_model(model: &ModelData) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(MODEL_MAGIC);
    let extended = model
        .primitives
        .iter()
        .any(|p| p.mesh.has_twelve_influences() || !p.mesh.skin_sections.is_empty());
    w.u32(if extended {
        MODEL_VERSION
    } else {
        MODEL_VERSION_BASE
    });

    w.len(model.images.len());
    for image in &model.images {
        match image {
            TextureData::Image(image) => {
                w.u8(0);
                w.u32(image.width);
                w.u32(image.height);
                w.bytes(&image.rgba8);
            }
            TextureData::Cooked(texture) => {
                w.u8(1);
                w.texture(texture);
            }
            // Its levels are side entries named from the model's own pack name
            // ([`model_image_base`]). A reader from before Phase 28i refuses the model rather
            // than drawing it without them.
            TextureData::Streamed(texture) => {
                w.u8(2);
                w.streamed_texture(texture);
            }
        }
    }
    w.len(model.materials.len());
    for material in &model.materials {
        w.opt_str(material.name.as_deref());
        w.f32s(&material.base_color_factor);
        w.opt_texture(material.base_color_texture);
        w.f32(material.metallic_factor);
        w.f32(material.roughness_factor);
        w.opt_texture(material.metallic_roughness_texture);
        w.opt_texture(material.normal_texture);
        w.f32(material.normal_scale);
        w.opt_texture(material.occlusion_texture);
        w.f32(material.occlusion_strength);
        w.f32s(&material.emissive_factor);
        w.opt_texture(material.emissive_texture);
        w.u8(match material.alpha_mode {
            AlphaMode::Opaque => 0,
            AlphaMode::Mask => 1,
            AlphaMode::Blend => 2,
        });
        w.f32(material.alpha_cutoff);
        w.u8(u8::from(material.double_sided));
        let e = &material.extensions;
        w.f32(e.clearcoat);
        w.f32(e.clearcoat_roughness);
        w.f32s(&e.sheen_color);
        w.f32(e.sheen_roughness);
        w.f32(e.specular);
        w.f32s(&e.specular_color);
        w.f32(e.ior);
        w.f32(e.emissive_strength);
        w.f32(e.anisotropy);
        w.f32(e.anisotropy_rotation);
        w.f32(e.transmission);
        w.f32(e.thickness);
        w.f32(e.attenuation_distance);
        w.f32s(&e.attenuation_color);
        w.f32(e.iridescence);
        w.f32(e.iridescence_ior);
        w.f32(e.iridescence_thickness_min);
        w.f32(e.iridescence_thickness_max);
        w.opt_texture(material.clearcoat_texture);
        w.opt_texture(material.sheen_texture);
        w.opt_texture(material.layer_texture);
        let t = &material.texture_transform;
        w.f32s(&t.offset);
        w.f32(t.rotation);
        w.f32s(&t.scale);
        w.u8(u8::from(material.unlit));
    }
    w.len(model.primitives.len());
    for primitive in &model.primitives {
        let mesh = &primitive.mesh;
        let quantized = QuantizedMesh::of(mesh);
        let twelve = mesh.has_twelve_influences();
        let sectioned = !mesh.skin_sections.is_empty();
        let narrow_joints = mesh
            .joints
            .iter()
            .chain(&mesh.joints1)
            .chain(&mesh.joints2[..if twelve { mesh.joints2.len() } else { 0 }])
            .flatten()
            .all(|&j| j <= u16::from(u8::MAX));
        w.u8(u8::from(quantized.is_some())
            | u8::from(narrow_joints) << 1
            | u8::from(twelve) << 2
            | u8::from(sectioned) << 3);
        w.len(mesh.positions.len());
        mesh.positions.iter().for_each(|v| w.f32s(v));
        match &quantized {
            Some(q) => {
                w.len(q.normals.len());
                q.normals.iter().flatten().for_each(|&v| w.i16(v));
                w.len(q.tangents.len());
                q.tangents.iter().flatten().for_each(|&v| w.i16(v));
            }
            None => {
                w.len(mesh.normals.len());
                mesh.normals.iter().for_each(|v| w.f32s(v));
                w.len(mesh.tangents.len());
                mesh.tangents.iter().for_each(|v| w.f32s(v));
            }
        }
        w.len(mesh.uvs.len());
        mesh.uvs.iter().for_each(|v| w.f32s(v));
        w.len(mesh.uvs1.len());
        mesh.uvs1.iter().for_each(|v| w.f32s(v));
        w.len(mesh.indices.len());
        mesh.indices.iter().for_each(|&i| w.u32(i));
        let third = [(&mesh.joints2, &mesh.weights2)];
        for (s, (joints, weights)) in [
            (&mesh.joints, &mesh.weights),
            (&mesh.joints1, &mesh.weights1),
        ]
        .into_iter()
        .chain(third[..usize::from(twelve)].iter().copied())
        .enumerate()
        {
            w.len(joints.len());
            for &j in joints.iter().flatten() {
                if narrow_joints {
                    w.u8(j as u8);
                } else {
                    w.u16(j);
                }
            }
            w.len(weights.len());
            match &quantized {
                Some(q) => {
                    let set = [&q.weights, &q.weights1, &q.weights2][s];
                    set.iter().flatten().for_each(|&v| w.u16(v));
                }
                None => weights.iter().for_each(|v| w.f32s(v)),
            }
        }
        w.len(mesh.colors.len());
        mesh.colors.iter().for_each(|v| w.f32s(v));
        w.len(mesh.cloth.len());
        mesh.cloth.iter().for_each(|&v| w.f32(v));
        w.len(mesh.morph_targets.len());
        for (t, target) in mesh.morph_targets.iter().enumerate() {
            w.str(&target.name);
            w.len(target.indices.len());
            target.indices.iter().for_each(|&i| w.u32(i));
            let lists = [&target.positions, &target.normals, &target.tangents];
            for (l, deltas) in lists.into_iter().enumerate() {
                w.len(deltas.len());
                match &quantized {
                    Some(q) => {
                        let (scale, values) = &q.targets[t][l];
                        w.f32(*scale);
                        values.iter().flatten().for_each(|&v| w.i16(v));
                    }
                    None => deltas.iter().for_each(|v| w.f32s(v)),
                }
            }
        }
        w.meshlets(mesh.meshlets.as_ref());
        if sectioned {
            w.len(mesh.skin_sections.len());
            for section in &mesh.skin_sections {
                w.u32(section.first_triangle);
                w.u32(section.triangles);
                w.len(section.joints.len());
                section.joints.iter().for_each(|&j| w.u16(j));
            }
        }
        w.opt_index(primitive.material);
        primitive.transform.iter().for_each(|column| w.f32s(column));
        w.opt_str(primitive.name.as_deref());
        w.len(primitive.variant_materials.len());
        for &(variant, material) in &primitive.variant_materials {
            w.len(variant);
            w.len(material);
        }
    }
    match &model.skeleton {
        None => w.u8(0),
        Some(skeleton) => {
            w.u8(1);
            w.len(skeleton.joints.len());
            for joint in &skeleton.joints {
                w.str(&joint.name);
                w.opt_index(joint.parent);
                w.f32s(&joint.rest.translation.to_array());
                w.f32s(&joint.rest.rotation.to_array());
                w.f32s(&joint.rest.scale.to_array());
            }
            w.len(skeleton.inverse_bind.len());
            skeleton
                .inverse_bind
                .iter()
                .for_each(|m| w.f32s(&m.to_cols_array()));
            w.f32s(&skeleton.root.to_cols_array());
        }
    }
    w.len(model.animations.len());
    for clip in &model.animations {
        w.str(&clip.name);
        w.f32(clip.duration);
        w.len(clip.channels.len());
        for channel in &clip.channels {
            w.len(channel.joint);
            w.u8(u8::from(channel.step));
            w.len(channel.times.len());
            channel.times.iter().for_each(|&t| w.f32(t));
            // A channel whose every value sits on the 16-bit grids (see
            // `animation_compression`) is written short; kinds 6 to 8 are 0 to 2 that way.
            if let Some((scale, keys)) = crate::animation_compression::quantized_keys(channel) {
                let (kind, width) = match &channel.values {
                    Keyframes::Translation(_) => (6, 3),
                    Keyframes::Rotation(_) => (7, 4),
                    _ => (8, 3),
                };
                w.u8(kind);
                w.len(keys.len() / width);
                if kind != 7 {
                    w.f32(scale);
                }
                keys.iter().for_each(|&q| w.i16(q));
                continue;
            }
            match &channel.values {
                Keyframes::Translation(values) => {
                    w.u8(0);
                    w.len(values.len());
                    values.iter().for_each(|v| w.f32s(&v.to_array()));
                }
                Keyframes::Rotation(values) => {
                    w.u8(1);
                    w.len(values.len());
                    values.iter().for_each(|v| w.f32s(&v.to_array()));
                }
                Keyframes::Scale(values) => {
                    w.u8(2);
                    w.len(values.len());
                    values.iter().for_each(|v| w.f32s(&v.to_array()));
                }
                Keyframes::CubicTranslation(keys) => {
                    w.u8(3);
                    w.len(keys.len());
                    keys.iter().flatten().for_each(|v| w.f32s(&v.to_array()));
                }
                Keyframes::CubicRotation(keys) => {
                    w.u8(4);
                    w.len(keys.len());
                    keys.iter().flatten().for_each(|v| w.f32s(&v.to_array()));
                }
                Keyframes::CubicScale(keys) => {
                    w.u8(5);
                    w.len(keys.len());
                    keys.iter().flatten().for_each(|v| w.f32s(&v.to_array()));
                }
            }
        }
        w.len(clip.morph_channels.len());
        for channel in &clip.morph_channels {
            w.len(channel.target);
            w.u8(u8::from(channel.step));
            w.len(channel.times.len());
            channel.times.iter().for_each(|&t| w.f32(t));
            w.len(channel.values.len());
            channel.values.iter().for_each(|&v| w.f32(v));
            w.len(channel.tangents.len());
            channel.tangents.iter().for_each(|v| w.f32s(v));
        }
    }
    w.len(model.morph_names.len());
    model.morph_names.iter().for_each(|name| w.str(name));
    w.len(model.morph_defaults.len());
    model.morph_defaults.iter().for_each(|&v| w.f32(v));
    w.len(model.variants.len());
    model.variants.iter().for_each(|name| w.str(name));
    w.opt_str(model.copyright.as_deref());
    w.0
}

/// Deserializes a model written by [`encode_model`]. A streamed image's levels are named from
/// an empty base; [`decode_model_at`] names them from the model's own.
pub fn decode_model(bytes: &[u8]) -> Result<ModelData, String> {
    decode_model_at(bytes, "")
}

/// Deserializes a model read by the pack name (or path) `name`: its streamed images read their
/// levels from `name`'s side entries ([`model_image_base`]).
pub fn decode_model_at(bytes: &[u8], name: &str) -> Result<ModelData, String> {
    let mut r = Reader(bytes);
    if r.take(8)? != MODEL_MAGIC {
        return Err("not a cooked model".into());
    }
    let version = r.u32()?;
    if !(MODEL_VERSION_BASE..=MODEL_VERSION).contains(&version) {
        return Err(format!(
            "cooked model version {version} is not supported (expected {MODEL_VERSION}); cook the assets again"
        ));
    }
    // Flags a version 8 model cannot carry.
    let known_flags = if version == MODEL_VERSION_BASE { 3 } else { 15 };

    let mut model = ModelData::default();
    for _ in 0..r.len()? {
        let image = match r.u8()? {
            0 => {
                let width = r.u32()?;
                let height = r.u32()?;
                let rgba8 = r.bytes()?.to_vec();
                if rgba8.len() as u64 != u64::from(width) * u64::from(height) * 4 {
                    return Err("image size does not match its pixels".into());
                }
                TextureData::Image(ImageData {
                    width,
                    height,
                    rgba8,
                })
            }
            1 => TextureData::Cooked(r.texture()?),
            2 => TextureData::Streamed(
                r.streamed_texture(&model_image_base(name, model.images.len()))?,
            ),
            other => return Err(format!("unknown image kind {other}")),
        };
        model.images.push(image);
    }
    for _ in 0..r.len()? {
        model.materials.push(MaterialData {
            name: r.opt_str()?,
            base_color_factor: r.f32s()?,
            base_color_texture: r.opt_texture()?,
            metallic_factor: r.f32()?,
            roughness_factor: r.f32()?,
            metallic_roughness_texture: r.opt_texture()?,
            normal_texture: r.opt_texture()?,
            normal_scale: r.f32()?,
            occlusion_texture: r.opt_texture()?,
            occlusion_strength: r.f32()?,
            emissive_factor: r.f32s()?,
            emissive_texture: r.opt_texture()?,
            alpha_mode: match r.u8()? {
                0 => AlphaMode::Opaque,
                1 => AlphaMode::Mask,
                2 => AlphaMode::Blend,
                other => return Err(format!("unknown alpha mode {other}")),
            },
            alpha_cutoff: r.f32()?,
            double_sided: r.u8()? != 0,
            extensions: crate::extensions::MaterialExtensions {
                clearcoat: r.f32()?,
                clearcoat_roughness: r.f32()?,
                sheen_color: r.f32s()?,
                sheen_roughness: r.f32()?,
                specular: r.f32()?,
                specular_color: r.f32s()?,
                ior: r.f32()?,
                emissive_strength: r.f32()?,
                anisotropy: r.f32()?,
                anisotropy_rotation: r.f32()?,
                transmission: r.f32()?,
                thickness: r.f32()?,
                attenuation_distance: r.f32()?,
                attenuation_color: r.f32s()?,
                iridescence: r.f32()?,
                iridescence_ior: r.f32()?,
                iridescence_thickness_min: r.f32()?,
                iridescence_thickness_max: r.f32()?,
            },
            clearcoat_texture: r.opt_texture()?,
            sheen_texture: r.opt_texture()?,
            layer_texture: r.opt_texture()?,
            texture_transform: crate::extensions::TextureTransform {
                offset: r.f32s()?,
                rotation: r.f32()?,
                scale: r.f32s()?,
            },
            unlit: r.u8()? != 0,
        });
    }
    for _ in 0..r.len()? {
        let flags = r.u8()?;
        if flags > known_flags {
            return Err(format!("unknown mesh flags {flags}"));
        }
        let (quantized, narrow_joints) = (flags & 1 != 0, flags & 2 != 0);
        let (twelve, sectioned) = (flags & 4 != 0, flags & 8 != 0);
        let positions = r.vec(|r| r.f32s())?;
        let (normals, tangents) = if quantized {
            (
                r.vec(|r| r.i16s().map(|q: [i16; 3]| q.map(from_snorm16)))?,
                r.vec(|r| r.i16s().map(|q: [i16; 4]| q.map(from_snorm16)))?,
            )
        } else {
            (r.vec(|r| r.f32s())?, r.vec(|r| r.f32s())?)
        };
        let uvs = r.vec(|r| r.f32s())?;
        let uvs1 = r.vec(|r| r.f32s())?;
        let indices = r.vec(|r| r.u32())?;
        let mut influences = || -> Result<Influences, String> {
            let joints = r.vec(|r| {
                let mut out = [0u16; 4];
                for j in &mut out {
                    *j = if narrow_joints {
                        u16::from(r.u8()?)
                    } else {
                        r.u16()?
                    };
                }
                Ok(out)
            })?;
            let weights = if quantized {
                r.vec(|r| Ok([r.u16()?, r.u16()?, r.u16()?, r.u16()?].map(from_unorm16)))?
            } else {
                r.vec(|r| r.f32s())?
            };
            Ok((joints, weights))
        };
        let (joints, weights) = influences()?;
        let (joints1, weights1) = influences()?;
        let (joints2, weights2) = if twelve {
            influences()?
        } else {
            Default::default()
        };
        let colors = r.vec(|r| r.f32s())?;
        let cloth = r.vec(|r| r.f32())?;
        let morph_targets = r.vec(|r| {
            let name = r.str()?;
            let indices = r.vec(|r| r.u32())?;
            let list = |r: &mut Reader<'_>| -> Result<Vec<[f32; 3]>, String> {
                if !quantized {
                    return r.vec(|r| r.f32s());
                }
                // The count comes first, then the scale the 16-bit values are fractions of.
                let count = r.len()?;
                let scale = r.f32()?;
                if count.saturating_mul(6) > r.0.len() {
                    return Err("cooked model is truncated".into());
                }
                (0..count)
                    .map(|_| Ok(r.i16s::<3>()?.map(|q| from_scaled16(q, scale))))
                    .collect()
            };
            let positions = list(r)?;
            let normals = list(r)?;
            let tangents = list(r)?;
            if positions.len() != indices.len()
                || (!normals.is_empty() && normals.len() != indices.len())
                || (!tangents.is_empty() && tangents.len() != indices.len())
            {
                return Err(format!(
                    "morph target `{name}` has lists of different lengths"
                ));
            }
            Ok(MorphTarget {
                name,
                indices,
                positions,
                normals,
                tangents,
            })
        })?;
        let vertex_count = positions.len();
        if morph_targets
            .iter()
            .any(|t| t.indices.iter().any(|&i| i as usize >= vertex_count))
        {
            return Err("a morph target moves a vertex the mesh does not have".into());
        }
        let mesh = MeshData {
            positions,
            normals,
            tangents,
            uvs,
            uvs1,
            indices,
            joints,
            weights,
            joints1,
            weights1,
            joints2,
            weights2,
            colors,
            cloth,
            morph_targets,
            meshlets: r.meshlets()?,
            skin_sections: if sectioned {
                r.vec(|r| {
                    Ok(crate::skin_sections::SkinSection {
                        first_triangle: r.u32()?,
                        triangles: r.u32()?,
                        joints: r.vec(|r| r.u16())?,
                    })
                })?
            } else {
                Vec::new()
            },
        };
        let triangles = mesh.indices.len() / 3;
        if mesh.skin_sections.iter().any(|s| {
            s.first_triangle as usize + s.triangles as usize > triangles
                || s.joints.len() > crate::animation::MAX_JOINTS_DOWNLEVEL
        }) {
            return Err("a skin section is outside its mesh or over the palette".into());
        }
        let material = r.opt_index()?;
        let transform = [r.f32s()?, r.f32s()?, r.f32s()?, r.f32s()?];
        let name = r.opt_str()?;
        let variant_materials = r.vec(|r| Ok((r.len()?, r.len()?)))?;
        model.primitives.push(Primitive {
            mesh,
            material,
            transform,
            name,
            variant_materials,
        });
    }
    if r.u8()? == 1 {
        let joints = r.vec(|r| {
            Ok(Joint {
                name: r.str()?,
                parent: r.opt_index()?,
                rest: JointPose {
                    translation: Vec3::from_array(r.f32s()?),
                    rotation: Quat::from_array(r.f32s()?),
                    scale: Vec3::from_array(r.f32s()?),
                },
            })
        })?;
        let inverse_bind = r.vec(|r| Ok(Mat4::from_cols_array(&r.f32s()?)))?;
        let root = Mat4::from_cols_array(&r.f32s()?);
        model.skeleton = Some(Skeleton {
            joints,
            inverse_bind,
            root,
        });
    }
    model.animations = r.vec(|r| {
        let name = r.str()?;
        let duration = r.f32()?;
        let channels = r.vec(|r| {
            let joint = r.len()?;
            let step = r.u8()? != 0;
            let times = r.vec(|r| r.f32())?;
            let values = match r.u8()? {
                kind @ (6 | 8) => {
                    let count = r.len()?;
                    let scale = r.f32()?;
                    if count.saturating_mul(6) > r.0.len() {
                        return Err("cooked model is truncated".into());
                    }
                    let values = (0..count)
                        .map(|_| {
                            let q = r.i16s::<3>()?;
                            Ok(Vec3::from_array(q.map(|q| {
                                crate::animation_compression::from_scaled16(q, scale)
                            })))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    if kind == 6 {
                        Keyframes::Translation(values)
                    } else {
                        Keyframes::Scale(values)
                    }
                }
                7 => Keyframes::Rotation(r.vec(|r| {
                    Ok(Quat::from_array(
                        r.i16s::<4>()?
                            .map(crate::animation_compression::from_snorm16),
                    ))
                })?),
                0 => Keyframes::Translation(r.vec(|r| Ok(Vec3::from_array(r.f32s()?)))?),
                1 => Keyframes::Rotation(r.vec(|r| Ok(Quat::from_array(r.f32s()?)))?),
                2 => Keyframes::Scale(r.vec(|r| Ok(Vec3::from_array(r.f32s()?)))?),
                3 => Keyframes::CubicTranslation(
                    r.vec(|r| Ok([r.f32s()?, r.f32s()?, r.f32s()?].map(Vec3::from_array)))?,
                ),
                4 => Keyframes::CubicRotation(
                    r.vec(|r| Ok([r.f32s()?, r.f32s()?, r.f32s()?].map(Quat::from_array)))?,
                ),
                5 => Keyframes::CubicScale(
                    r.vec(|r| Ok([r.f32s()?, r.f32s()?, r.f32s()?].map(Vec3::from_array)))?,
                ),
                other => return Err(format!("unknown keyframe kind {other}")),
            };
            Ok(Channel {
                joint,
                times,
                values,
                step,
            })
        })?;
        let morph_channels = r.vec(|r| {
            Ok(MorphChannel {
                target: r.len()?,
                step: r.u8()? != 0,
                times: r.vec(|r| r.f32())?,
                values: r.vec(|r| r.f32())?,
                tangents: r.vec(|r| r.f32s())?,
            })
        })?;
        Ok(AnimationClip {
            name,
            duration,
            channels,
            morph_channels,
        })
    })?;
    model.morph_names = r.vec(|r| r.str())?;
    model.morph_defaults = r.vec(|r| r.f32())?;
    model.variants = r.vec(|r| r.str())?;
    model.copyright = r.opt_str()?;
    if !r.0.is_empty() {
        return Err("trailing bytes after the model".into());
    }
    Ok(model)
}

/// One set of four influences per vertex: the joints and their weights.
type Influences = (Vec<[u16; 4]>, Vec<[f32; 4]>);

/// How an encoding is stored.
fn encoding_code(encoding: TextureEncoding) -> u8 {
    match encoding {
        TextureEncoding::Rgba8 => 0,
        TextureEncoding::Bc7 => 1,
        TextureEncoding::Bc5 => 2,
        // Added after the version was 1, and a new value rather than a new version: a pack
        // cooked before them has none of them and still reads.
        TextureEncoding::Bc6h => 3,
        TextureEncoding::Rgba16f => 4,
        // Phase 75a, the same way.
        TextureEncoding::Bc1 => 5,
        TextureEncoding::Bc4 => 6,
        // Phase 100A11, the same way.
        TextureEncoding::Astc4x4 => 7,
        TextureEncoding::Astc8x8 => 8,
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn len(&mut self, v: usize) {
        self.u32(u32::try_from(v).expect("fewer than 2^32 items"));
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn f32s(&mut self, values: &[f32]) {
        values.iter().for_each(|&v| self.f32(v));
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.len(bytes.len());
        self.0.extend_from_slice(bytes);
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn opt_str(&mut self, s: Option<&str>) {
        self.u8(u8::from(s.is_some()));
        if let Some(s) = s {
            self.str(s);
        }
    }
    /// A mesh's meshlets, or a zero where it has none (a skinned mesh, or one with no
    /// triangles). The tables are written as they are; the descriptors' offsets are into them.
    fn meshlets(&mut self, meshlets: Option<&MeshletData>) {
        let Some(data) = meshlets else {
            self.u8(0);
            return;
        };
        self.u8(1);
        self.len(data.meshlets.len());
        for m in &data.meshlets {
            self.u32(m.vertex_offset);
            self.u32(m.vertex_count);
            self.u32(m.triangle_offset);
            self.u32(m.triangle_count);
            self.f32s(&m.center);
            self.f32(m.radius);
            self.f32s(&m.cone_axis);
            self.f32(m.cone_cutoff);
        }
        self.len(data.vertices.len());
        data.vertices.iter().for_each(|&v| self.u32(v));
        self.bytes(&data.triangles);
    }

    /// `None` is stored as `u32::MAX`.
    fn opt_index(&mut self, index: Option<usize>) {
        self.u32(index.map_or(u32::MAX, |i| u32::try_from(i).expect("index fits u32")));
    }
    fn texture(&mut self, texture: &CookedTexture) {
        self.u32(texture.width);
        self.u32(texture.height);
        self.u8(encoding_code(texture.encoding));
        self.len(texture.levels.len());
        texture.levels.iter().for_each(|level| self.bytes(level));
    }
    /// A streamed texture's header and tail: what [`Writer::texture`] writes, with each streamed
    /// level's content hash and size where its bytes would be.
    fn streamed_texture(&mut self, texture: &StreamedTexture) {
        self.u32(texture.width);
        self.u32(texture.height);
        self.u8(encoding_code(texture.encoding));
        self.len(texture.streamed_levels.len());
        for &(hash, size) in &texture.streamed_levels {
            self.u64(hash);
            self.u64(size);
        }
        self.len(texture.tail.len());
        texture.tail.iter().for_each(|level| self.bytes(level));
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    /// An image index (`u32::MAX` for none) and its UV set.
    fn opt_texture(&mut self, texture: Option<TextureRef>) {
        self.opt_index(texture.map(|t| t.image));
        self.u32(texture.map_or(0, |t| t.uv_set));
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("cooked model is truncated".into());
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().expect("2")))
    }
    fn i16s<const N: usize>(&mut self) -> Result<[i16; N], String> {
        let mut out = [0; N];
        for v in &mut out {
            *v = i16::from_le_bytes(self.take(2)?.try_into().expect("2"));
        }
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4")))
    }
    fn len(&mut self) -> Result<usize, String> {
        Ok(self.u32()? as usize)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn f32s<const N: usize>(&mut self) -> Result<[f32; N], String> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }
    fn bytes(&mut self) -> Result<&'a [u8], String> {
        let len = self.len()?;
        self.take(len)
    }
    fn str(&mut self) -> Result<String, String> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| "name is not UTF-8".to_string())
    }
    fn opt_str(&mut self) -> Result<Option<String>, String> {
        match self.u8()? {
            0 => Ok(None),
            _ => self.str().map(Some),
        }
    }
    fn opt_index(&mut self) -> Result<Option<usize>, String> {
        Ok(match self.u32()? {
            u32::MAX => None,
            i => Some(i as usize),
        })
    }
    fn encoding(&mut self) -> Result<TextureEncoding, String> {
        Ok(match self.u8()? {
            0 => TextureEncoding::Rgba8,
            1 => TextureEncoding::Bc7,
            2 => TextureEncoding::Bc5,
            3 => TextureEncoding::Bc6h,
            4 => TextureEncoding::Rgba16f,
            5 => TextureEncoding::Bc1,
            6 => TextureEncoding::Bc4,
            7 => TextureEncoding::Astc4x4,
            8 => TextureEncoding::Astc8x8,
            other => return Err(format!("unknown texture encoding {other}")),
        })
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8")))
    }
    /// A streamed texture written by [`Writer::streamed_texture`], reading its levels from the
    /// side entries named from `base`.
    fn streamed_texture(&mut self, base: &str) -> Result<StreamedTexture, String> {
        let width = self.u32()?;
        let height = self.u32()?;
        let encoding = self.encoding()?;
        let streamed_levels = self.vec(|r| Ok((r.u64()?, r.u64()?)))?;
        let tail = self.vec(|r| r.bytes().map(<[u8]>::to_vec))?;
        let texture = StreamedTexture {
            width,
            height,
            encoding,
            streamed_levels,
            tail,
            source: MipSource::Pack { base: base.into() },
        };
        texture.validate()?;
        Ok(texture)
    }
    fn texture(&mut self) -> Result<CookedTexture, String> {
        let width = self.u32()?;
        let height = self.u32()?;
        let encoding = self.encoding()?;
        let levels = self.vec(|r| r.bytes().map(<[u8]>::to_vec))?;
        let texture = CookedTexture {
            width,
            height,
            encoding,
            levels,
        };
        texture.validate()?;
        Ok(texture)
    }
    /// A mesh's meshlets, written by [`Writer::meshlets`]. Every run is checked against the
    /// tables it points into, so a corrupt file is a load error rather than a read past the
    /// end of a buffer on the GPU.
    fn meshlets(&mut self) -> Result<Option<MeshletData>, String> {
        if self.u8()? == 0 {
            return Ok(None);
        }
        let meshlets = self.vec(|r| {
            Ok(Meshlet {
                vertex_offset: r.u32()?,
                vertex_count: r.u32()?,
                triangle_offset: r.u32()?,
                triangle_count: r.u32()?,
                center: r.f32s()?,
                radius: r.f32()?,
                cone_axis: r.f32s()?,
                cone_cutoff: r.f32()?,
            })
        })?;
        let vertices = self.vec(|r| r.u32())?;
        let triangles = self.bytes()?.to_vec();
        let data = MeshletData {
            meshlets,
            vertices,
            triangles,
        };
        for m in &data.meshlets {
            let vertex_end = m.vertex_offset as usize + m.vertex_count as usize;
            let triangle_end = m.triangle_offset as usize + m.triangle_count as usize * 3;
            if vertex_end > data.vertices.len() || triangle_end > data.triangles.len() {
                return Err("a meshlet points outside its tables".into());
            }
            if m.vertex_count as usize > crate::meshlets::MESHLET_MAX_VERTICES
                || m.triangle_count as usize > crate::meshlets::MESHLET_MAX_TRIANGLES
            {
                return Err("a meshlet is larger than the limits allow".into());
            }
        }
        Ok(Some(data))
    }

    fn opt_texture(&mut self) -> Result<Option<TextureRef>, String> {
        let image = self.opt_index()?;
        let uv_set = self.u32()?;
        Ok(image.map(|image| TextureRef { image, uv_set }))
    }
    /// A length-prefixed list. The length is checked against the remaining bytes (every item
    /// takes at least one) so a corrupt count can't reserve a huge allocation.
    fn vec<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let len = self.len()?;
        if len > self.0.len() {
            return Err("cooked model is truncated".into());
        }
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(item(self)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod hull_tests {
    use super::*;

    #[test]
    fn hulls_round_trip_and_reject_bad_bytes() {
        let points = [[0.0, 1.0, -2.5], [f32::MIN_POSITIVE, 3.0, 4.0]];
        let bytes = encode_hull(&points);
        assert_eq!(decode_hull(&bytes).unwrap(), points);
        assert!(decode_hull(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode_hull(b"ACKMODEL").is_err());
        assert_eq!(
            hull_name(std::path::Path::new("models/rock.gltf")),
            std::path::PathBuf::from("models/rock.gltf.hull")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ModelData {
        let mut mesh = MeshData::cube(1.0);
        mesh.uvs1 = mesh.uvs.iter().map(|[u, v]| [v * 0.5, u * 0.5]).collect();
        mesh.joints = vec![[0, 1, 0, 0]; mesh.positions.len()];
        mesh.weights = vec![[0.25, 0.75, 0.0, 0.0]; mesh.positions.len()];
        // Off the 16-bit grids on purpose: this mesh must take the exact path.
        mesh.joints1 = vec![[1, 0, 0, 0]; mesh.positions.len()];
        mesh.weights1 = vec![[0.1, 0.0, 0.0, 0.0]; mesh.positions.len()];
        mesh.colors = vec![[0.1, 0.2, 0.3, 1.0]; mesh.positions.len()];
        mesh.cloth = (0..mesh.positions.len()).map(|i| i as f32 / 24.0).collect();
        mesh.morph_targets = vec![
            MorphTarget {
                name: "jawOpen".into(),
                indices: vec![1, 5],
                positions: vec![[0.0, -0.013, 0.002], [0.1, 0.2, 0.3]],
                normals: vec![[0.0, 0.1, 0.0], [0.0; 3]],
                tangents: Vec::new(),
            },
            MorphTarget {
                name: "empty".into(),
                ..Default::default()
            },
        ];
        ModelData {
            primitives: vec![
                Primitive {
                    mesh,
                    material: Some(0),
                    transform: Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)).to_cols_array_2d(),
                    name: Some("Body".into()),
                    variant_materials: vec![(1, 0)],
                },
                // Unskinned, so it carries meshlets: one primitive of the sample has
                // them and the other has none, and both round-trip.
                Primitive::new(
                    {
                        let mut plane = MeshData::plane(2.0, 1.0);
                        plane.build_meshlets();
                        plane
                    },
                    None,
                    Mat4::IDENTITY.to_cols_array_2d(),
                ),
            ],
            materials: vec![MaterialData {
                name: Some("Body".into()),
                base_color_factor: [0.1, 0.2, 0.3, 1.0],
                base_color_texture: Some(TextureRef::new(0)),
                metallic_factor: 0.25,
                roughness_factor: 0.75,
                metallic_roughness_texture: Some(TextureRef::new(1)),
                normal_texture: Some(TextureRef {
                    image: 1,
                    uv_set: 1,
                }),
                normal_scale: 0.5,
                occlusion_texture: None,
                occlusion_strength: 0.8,
                emissive_factor: [1.0, 0.5, 0.0],
                emissive_texture: Some(TextureRef::new(0)),
                alpha_mode: AlphaMode::Mask,
                alpha_cutoff: 0.25,
                double_sided: true,
                // Every extension at a value that is not its default, so the round trip has
                // something to lose if a field is dropped from the format.
                extensions: crate::extensions::MaterialExtensions {
                    clearcoat: 0.7,
                    clearcoat_roughness: 0.2,
                    sheen_color: [0.3, 0.4, 0.5],
                    sheen_roughness: 0.6,
                    specular: 0.8,
                    specular_color: [0.9, 0.8, 0.7],
                    ior: 1.7,
                    emissive_strength: 3.0,
                    anisotropy: 0.5,
                    anisotropy_rotation: 1.1,
                    transmission: 0.9,
                    thickness: 0.05,
                    attenuation_distance: 2.5,
                    attenuation_color: [0.1, 0.9, 0.2],
                    iridescence: 0.4,
                    iridescence_ior: 1.35,
                    iridescence_thickness_min: 120.0,
                    iridescence_thickness_max: 450.0,
                },
                clearcoat_texture: Some(TextureRef::new(1)),
                sheen_texture: Some(TextureRef {
                    image: 0,
                    uv_set: 1,
                }),
                layer_texture: Some(TextureRef::new(0)),
                texture_transform: crate::extensions::TextureTransform {
                    offset: [0.25, 0.5],
                    rotation: 0.3,
                    scale: [2.0, 3.0],
                },
                unlit: true,
            }],
            images: vec![
                TextureData::Image(ImageData {
                    width: 2,
                    height: 1,
                    rgba8: vec![1, 2, 3, 4, 5, 6, 7, 8],
                }),
                TextureData::Cooked(CookedTexture::cook(
                    &ImageData {
                        width: 4,
                        height: 4,
                        rgba8: (0..64).collect(),
                    },
                    TextureUsage {
                        normal: true,
                        ..Default::default()
                    },
                    true,
                )),
            ],
            skeleton: Some(Skeleton {
                joints: vec![
                    Joint {
                        name: "Hips".into(),
                        parent: None,
                        rest: JointPose::default(),
                    },
                    Joint {
                        name: "Arm".into(),
                        parent: Some(0),
                        rest: JointPose {
                            translation: Vec3::Y,
                            rotation: Quat::from_rotation_z(0.5),
                            scale: Vec3::splat(2.0),
                        },
                    },
                ],
                inverse_bind: vec![Mat4::IDENTITY, Mat4::from_translation(-Vec3::Y)],
                root: Mat4::from_scale(Vec3::splat(0.5)),
            }),
            animations: vec![AnimationClip {
                name: "Wave".into(),
                duration: 1.5,
                channels: vec![
                    Channel {
                        joint: 1,
                        times: vec![0.0, 1.5],
                        values: Keyframes::Rotation(vec![
                            Quat::IDENTITY,
                            Quat::from_rotation_z(1.0),
                        ]),
                        step: false,
                    },
                    Channel {
                        joint: 0,
                        times: vec![0.0],
                        values: Keyframes::Translation(vec![Vec3::X]),
                        step: true,
                    },
                    Channel {
                        joint: 0,
                        times: vec![0.5],
                        values: Keyframes::Scale(vec![Vec3::ONE]),
                        step: false,
                    },
                    Channel {
                        joint: 1,
                        times: vec![0.0, 1.0],
                        values: Keyframes::CubicRotation(vec![
                            [Quat::IDENTITY, Quat::IDENTITY, Quat::from_rotation_x(0.1)],
                            [
                                Quat::from_rotation_x(0.2),
                                Quat::from_rotation_x(1.0),
                                Quat::IDENTITY,
                            ],
                        ]),
                        step: false,
                    },
                    Channel {
                        joint: 0,
                        times: vec![0.25],
                        values: Keyframes::CubicTranslation(vec![[Vec3::X, Vec3::Y, Vec3::Z]]),
                        step: false,
                    },
                    Channel {
                        joint: 0,
                        times: vec![0.75],
                        values: Keyframes::CubicScale(vec![[Vec3::ZERO, Vec3::ONE, Vec3::X]]),
                        step: false,
                    },
                ],
                morph_channels: vec![MorphChannel {
                    target: 0,
                    times: vec![0.0, 1.5],
                    values: vec![0.0, 0.8],
                    tangents: vec![[0.0, 0.5], [0.5, 0.0]],
                    step: false,
                }],
            }],
            morph_names: vec!["jawOpen".into(), "empty".into()],
            morph_defaults: vec![0.25, 0.0],
            variants: vec!["Casual".into(), "Armour".into()],
            copyright: Some("CC0, nobody in particular".into()),
        }
    }

    /// Quantizing snaps a character mesh onto the 16-bit grids, after which the encoder
    /// takes the short form for it on its own -- and the round trip is still exact.
    #[test]
    fn quantized_character_meshes_are_smaller_and_still_round_trip_exactly() {
        let exact = sample();
        let mut snapped = exact.clone();
        quantize_character_meshes(&mut snapped);
        assert_ne!(snapped, exact, "the sample is off the grid to begin with");
        let (before, after) = (&exact.primitives[0].mesh, &snapped.primitives[0].mesh);
        assert_eq!(
            after.positions, before.positions,
            "positions are never touched"
        );
        assert_eq!(after.uvs, before.uvs);
        for (a, b) in after
            .normals
            .iter()
            .flatten()
            .zip(before.normals.iter().flatten())
        {
            assert!((a - b).abs() <= 0.5 / 32767.0 + f32::EPSILON, "{a} vs {b}");
        }
        let jaw = &after.morph_targets[0];
        for (a, b) in jaw
            .positions
            .iter()
            .flatten()
            .zip(before.morph_targets[0].positions.iter().flatten())
        {
            assert!((a - b).abs() <= 0.3 / 32767.0, "{a} vs {b}");
        }
        assert_eq!(
            snapped.primitives[1], exact.primitives[1],
            "a mesh with no shapes and four influences is left alone"
        );

        let bytes = encode_model(&snapped);
        assert_eq!(decode_model(&bytes).unwrap(), snapped, "bit for bit");
        assert!(bytes.len() < encode_model(&exact).len());
        let mut again = snapped.clone();
        quantize_character_meshes(&mut again);
        assert_eq!(again, snapped, "quantizing twice changes nothing");
    }

    /// Compressed clips take the short keyframe kinds and come back bit for bit.
    #[test]
    fn compressed_animations_cook_smaller_and_round_trip_exactly() {
        let mut model = ModelData {
            animations: crate::test_human::test_human(Default::default()).animations,
            ..Default::default()
        };
        // Bake the walk the way an exporter would: a key on every frame.
        let walk = &mut model.animations[0];
        let swing = walk.channels[0].clone();
        let times: Vec<f32> = (0..=60).map(|i| i as f32 / 60.0).collect();
        let mut poses = vec![JointPose::default(); 256];
        let values = times
            .iter()
            .map(|&t| {
                walk.sample(t, &mut poses);
                poses[swing.joint].rotation
            })
            .collect();
        walk.channels[0] = Channel {
            times,
            values: Keyframes::Rotation(values),
            ..swing
        };
        let raw = encode_model(&model);
        assert_eq!(decode_model(&raw).unwrap(), model);

        crate::animation_compression::compress_animations(
            &mut model.animations,
            &Default::default(),
        );
        let small = encode_model(&model);
        assert_eq!(decode_model(&small).unwrap(), model, "bit for bit");
        assert!(
            small.len() * 2 < raw.len(),
            "{} -> {}",
            raw.len(),
            small.len()
        );
    }

    #[test]
    fn a_morph_target_that_names_a_missing_vertex_is_refused() {
        let mut model = sample();
        model.primitives[0].mesh.morph_targets[0].indices[1] = 9_999;
        let error = decode_model(&encode_model(&model)).unwrap_err();
        assert!(error.contains("morph target"), "{error}");
    }

    #[test]
    fn round_trips_exactly() {
        let model = sample();
        let bytes = encode_model(&model);
        assert!(is_cooked_model(&bytes));
        assert_eq!(decode_model(&bytes).unwrap(), model);
        assert_eq!(
            decode_model(&encode_model(&ModelData::default())).unwrap(),
            ModelData::default()
        );
    }

    /// Meshlets survive cooking, and a file whose tables don't line up is refused rather than
    /// handed to the GPU to read past the end of.
    #[test]
    fn meshlets_round_trip_and_bad_tables_are_refused() {
        let model = sample();
        let decoded = decode_model(&encode_model(&model)).unwrap();
        let meshlets = decoded.primitives[1]
            .mesh
            .meshlets
            .as_ref()
            .expect("the plane carries meshlets");
        assert_eq!(
            meshlets,
            model.primitives[1].mesh.meshlets.as_ref().unwrap()
        );
        assert!(decoded.primitives[0].mesh.meshlets.is_none(), "skinned");

        let mut broken = model.clone();
        broken.primitives[1]
            .mesh
            .meshlets
            .as_mut()
            .unwrap()
            .meshlets[0]
            .vertex_count = 8_000;
        let error = decode_model(&encode_model(&broken)).unwrap_err();
        assert!(error.contains("meshlet"), "{error}");

        let mut past_the_end = model.clone();
        past_the_end.primitives[1]
            .mesh
            .meshlets
            .as_mut()
            .unwrap()
            .meshlets[0]
            .vertex_offset = 9;
        let error = decode_model(&encode_model(&past_the_end)).unwrap_err();
        assert!(error.contains("outside its tables"), "{error}");
    }

    #[test]
    fn textures_round_trip_and_models_cook_their_material_images() {
        let image = ImageData {
            width: 8,
            height: 4,
            rgba8: (0..128).map(|i| (i * 2) as u8).collect(),
        };
        let usage = TextureUsage {
            color: true,
            ..Default::default()
        };
        let texture = CookedTexture::cook(&image, usage, true);
        let bytes = encode_texture(&texture);
        assert!(is_cooked_texture(&bytes));
        assert_eq!(decode_texture(&bytes).unwrap(), texture);
        for cut in [0, 7, 12, bytes.len() - 1] {
            assert!(decode_texture(&bytes[..cut]).is_err(), "cut at {cut}");
        }

        let mut model = ModelData {
            images: vec![
                TextureData::Image(image.clone()),
                TextureData::Image(image.clone()),
                TextureData::Image(image.clone()),
            ],
            materials: vec![MaterialData {
                base_color_texture: Some(TextureRef::new(0)),
                normal_texture: Some(TextureRef::new(1)),
                ..Default::default()
            }],
            ..Default::default()
        };
        cook_model_textures(&mut model, true);
        let encoding = |i: usize| match &model.images[i] {
            TextureData::Cooked(texture) => Some(texture.encoding),
            TextureData::Image(_) | TextureData::Streamed(_) => None,
        };
        assert_eq!(encoding(0), Some(TextureEncoding::Bc7));
        assert_eq!(encoding(1), Some(TextureEncoding::Bc5));
        assert_eq!(encoding(2), None, "unused images stay as they are");
        assert_eq!(decode_model(&encode_model(&model)).unwrap(), model);
    }

    /// A noisy picture, cooked to BC7.
    fn streamable(width: u32, height: u32) -> CookedTexture {
        let rgba8 = (0..width * height)
            .flat_map(|i| {
                let (x, y) = (i % width, i / width);
                [(x * 7 + y) as u8, (y * 3) as u8, (x ^ y) as u8, 255]
            })
            .collect();
        let image = ImageData {
            width,
            height,
            rgba8,
        };
        let usage = TextureUsage {
            color: true,
            ..Default::default()
        };
        CookedTexture::cook(&image, usage, true)
    }

    /// Phase 28i: a streamed texture (version 2) keeps its tail inline and its top levels in
    /// side entries, and reading them back gives exactly the version 1 texture it was split
    /// from. Version 1 still decodes as it always did.
    #[test]
    fn streamed_textures_round_trip_through_side_entries() {
        let texture = streamable(512, 256);
        assert_eq!(texture.levels.len(), 10);
        let streamed = StreamedTexture::from_cooked(&texture, 256).expect("it streams");
        // 512×256 and 256×128 are above the tail; 128×64 starts it.
        assert_eq!(streamed.streamed(), 2);
        assert_eq!(streamed.tail.len(), 8);
        assert_eq!(streamed.to_cooked().unwrap(), texture, "the memory source");

        let header = encode_streamed_texture(&streamed);
        assert!(is_cooked_texture(&header));
        assert!(
            header.len() < texture.levels[2..].iter().map(Vec::len).sum::<usize>() + 128,
            "the header holds the tail and two hashes, nothing more"
        );
        assert!(
            decode_texture(&header).is_err(),
            "a v2 texture needs its name"
        );

        let dir = std::env::temp_dir().join(format!("ackee_streamed_{}", std::process::id()));
        let mut pack = ackee_vfs::PackWriter::new();
        pack.add("textures/wall.png", header.clone(), true).unwrap();
        for (name, bytes) in streamed_side_entries(&streamed, "textures/wall.png").unwrap() {
            pack.add(&name, bytes, true).unwrap();
        }
        assert!(pack.contains("textures/wall.png.m0") && pack.contains("textures/wall.png.m1"));
        assert!(!pack.contains("textures/wall.png.m2"), "the tail is inline");
        ackee_vfs::mount(&dir, ackee_vfs::Pack::from_bytes(pack.to_bytes()).unwrap());

        let name = dir.join("textures/wall.png");
        let decoded = decode_texture_data(&header, &name.to_string_lossy()).unwrap();
        let TextureData::Streamed(decoded) = decoded else {
            panic!("a v2 texture decodes as streamed");
        };
        assert_eq!(decoded, streamed, "same header and tail");
        assert!(matches!(decoded.source, MipSource::Pack { .. }));
        assert_eq!(decoded.to_cooked().unwrap(), texture, "the pack source");
        assert_eq!(decoded.read_level(1).unwrap(), texture.levels[1]);
        assert_eq!(decoded.tail_texture().levels, texture.levels[2..]);
        // A level that is not the one the cook recorded is refused, not drawn.
        let wrong = decoded
            .clone()
            .with_pack_base(&dir.join("textures/other").to_string_lossy());
        assert!(wrong.read_level(0).is_err());
        ackee_vfs::unmount(&dir);

        // Truncated headers are errors, never panics.
        for cut in [0, 7, 12, 30, header.len() - 1] {
            assert!(
                decode_texture_data(&header[..cut], "x").is_err(),
                "cut at {cut}"
            );
        }
        // Version 1 is untouched by all of this.
        let v1 = encode_texture(&texture);
        assert_eq!(
            decode_texture_data(&v1, "x").unwrap(),
            TextureData::Cooked(texture.clone())
        );
        assert_eq!(&v1[8..12], &1u32.to_le_bytes());
    }

    /// What streams: only levels above the tail, only textures at least the minimum size, and
    /// a block-compressed tail always starts on whole blocks.
    #[test]
    fn the_split_keeps_small_textures_whole_and_blocks_aligned() {
        let bc7 = TextureEncoding::Bc7;
        assert_eq!(StreamedTexture::streamed_count(128, 128, bc7, 256), 0);
        assert_eq!(StreamedTexture::streamed_count(256, 256, bc7, 256), 1);
        assert_eq!(StreamedTexture::streamed_count(2048, 2048, bc7, 256), 4);
        assert_eq!(
            StreamedTexture::streamed_count(512, 512, bc7, 1024),
            0,
            "min size"
        );
        // 2048 × 8: a tail at 128 × 1 is not whole blocks, nor is one at 256 × 1 or 512 × 2;
        // 1024 × 4 is, so only the top level streams.
        assert_eq!(StreamedTexture::streamed_count(2048, 8, bc7, 256), 1);
        assert_eq!(StreamedTexture::streamed_count(2048, 2, bc7, 256), 0);
        assert_eq!(
            StreamedTexture::streamed_count(2048, 8, TextureEncoding::Rgba8, 256),
            4
        );
        // 1024 × 64: the tail would start at 128 × 8, which is whole blocks.
        assert_eq!(StreamedTexture::streamed_count(1024, 64, bc7, 256), 3);
        assert!(StreamedTexture::from_cooked(&streamable(64, 64), 256).is_none());
    }

    /// An image cooked into a model can stream too (image kind 2): its levels are side entries
    /// named from the model, and a model with no streamed image is the bytes it always was.
    #[test]
    fn models_carry_streamed_images_by_name() {
        let texture = streamable(256, 256);
        let streamed = StreamedTexture::from_cooked(&texture, 256).unwrap();
        let mut model = ModelData {
            images: vec![
                TextureData::Cooked(streamable(64, 64)),
                TextureData::Streamed(streamed.clone()),
            ],
            ..Default::default()
        };
        let bytes = encode_model(&model);
        let decoded = decode_model_at(&bytes, "models/crate.glb").unwrap();
        let TextureData::Streamed(image) = &decoded.images[1] else {
            panic!("kind 2 decodes as streamed");
        };
        match &image.source {
            MipSource::Pack { base } => assert_eq!(&**base, "models/crate.glb.i1"),
            other => panic!("{other:?}"),
        }
        assert_eq!(decoded, model, "the same images by content");
        model.images.truncate(1);
        assert_eq!(
            bytes[8..12],
            encode_model(&model)[8..12],
            "the same version"
        );
    }

    #[test]
    fn light_probes_round_trip() {
        use crate::probes::{Probe, ProbeVolumeData};
        let volume = ProbeVolumeData {
            min: [-1.0, 0.0, -2.0],
            max: [1.0, 2.0, 2.0],
            counts: [2, 3, 2],
            probes: (0..12)
                .map(|i| Probe {
                    sh: [[i as f32, 0.5, -0.25], [0.1; 3], [0.2; 3], [-0.3; 3]],
                    distance: 1.5 + i as f32,
                    validity: 1.0,
                })
                .collect(),
        };
        let bytes = encode_light_probes(&volume);
        assert!(is_light_probes(&bytes));
        assert_eq!(decode_light_probes(&bytes).unwrap(), volume);
        for cut in [0, 7, 12, 30, bytes.len() - 1] {
            assert!(decode_light_probes(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(decode_light_probes(&extra).is_err());
        let mut wrong_counts = bytes;
        wrong_counts[36..40].copy_from_slice(&1u32.to_le_bytes());
        assert!(decode_light_probes(&wrong_counts).is_err());
    }

    #[test]
    fn sky_exposure_maps_round_trip() {
        use crate::sky_exposure::SkyExposure;
        let map = SkyExposure {
            origin: [-128.0, -64.0],
            cell_size: 2.0,
            size: (5, 3),
            exposure: (0..15).map(|i| i as u8 * 17).collect(),
            puddle: (0..15).map(|i| 255 - i as u8 * 17).collect(),
        };
        let bytes = encode_sky_exposure(&map);
        assert!(is_sky_exposure(&bytes));
        assert_eq!(decode_sky_exposure(&bytes).unwrap(), map);
        for cut in [0, 7, 12, 24, bytes.len() - 1] {
            assert!(decode_sky_exposure(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(decode_sky_exposure(&extra).is_err());
        let mut huge = bytes;
        huge[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_sky_exposure(&huge).is_err());
        assert_eq!(
            sky_exposure_name("terrain/island.terrain.ron"),
            "terrain/island.expo"
        );
    }

    #[test]
    fn environments_round_trip() {
        use crate::environment::{Environment, EnvironmentSettings, HdrImage};
        let image = HdrImage {
            width: 8,
            height: 4,
            rgb: (0..32).map(|i| [i as f32 * 0.25, 1.0, 0.5]).collect(),
        };
        let settings = EnvironmentSettings {
            skybox_size: 4,
            specular_size: 4,
            specular_mips: 3,
            samples: 8,
        };
        let environment = Environment::from_equirectangular(&image, settings);
        let bytes = encode_environment(&environment);
        assert!(is_cooked_environment(&bytes));
        assert_eq!(decode_environment(&bytes).unwrap(), environment);
        for cut in [0, 7, 12, 40, bytes.len() - 1] {
            assert!(decode_environment(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn rejects_damaged_data() {
        let bytes = encode_model(&sample());
        for cut in [0, 7, 12, 40, bytes.len() - 1] {
            assert!(decode_model(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(decode_model(&extra).is_err());
        let mut version = bytes;
        version[8] = 10;
        assert!(decode_model(&version).unwrap_err().contains("version"));
    }

    /// A model with nothing Phase 25 added is written as version 8, byte for byte what it was;
    /// one with a third set of influences or skin sections is version 9, and a version 8 reader's
    /// flags refuse it.
    #[test]
    fn twelve_influences_and_skin_sections_round_trip_as_version_9() {
        use crate::test_human::{TestHumanOptions, test_human};
        let plain = encode_model(&sample());
        assert_eq!(plain[8..12], MODEL_VERSION_BASE.to_le_bytes());

        let mut model = test_human(TestHumanOptions {
            joints: 400,
            segments: 4,
            helper_harness: true,
            influences: 12,
        });
        for primitive in &mut model.primitives {
            primitive.mesh.build_skin_sections();
        }
        assert!(model.primitives[0].mesh.has_twelve_influences());
        let harness = &model.primitives.last().unwrap().mesh;
        assert!(
            harness.skin_sections.len() > 1,
            "{}",
            harness.skin_sections.len()
        );
        let bytes = encode_model(&model);
        assert_eq!(bytes[8..12], MODEL_VERSION.to_le_bytes());
        assert_eq!(decode_model(&bytes).unwrap(), model);

        // Quantized too: the third set's weights ride the same 16-bit grid.
        let mut quantized = model.clone();
        quantize_character_meshes(&mut quantized);
        assert_eq!(decode_model(&encode_model(&quantized)).unwrap(), quantized);

        // The same bytes labelled version 8 carry flags version 8 does not have.
        let mut old = bytes;
        old[8..12].copy_from_slice(&MODEL_VERSION_BASE.to_le_bytes());
        assert!(decode_model(&old).is_err());
    }
}

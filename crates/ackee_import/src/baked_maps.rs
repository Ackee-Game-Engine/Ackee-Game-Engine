//! Maps baked from a high-poly mesh as a model is imported (Phase 57h): the import settings'
//! `mesh_maps` name a high-poly model (and, if wanted, a cage), and the import bakes its
//! detail onto the imported model's first UV set with `ackee_bake::mesh_maps` -- the
//! tangent-space normal, ambient occlusion, thickness, curvature and position the settings
//! ask for -- and writes them beside the model as PNGs, with a `<name>_baked.material.ron`
//! that wears the normal and occlusion maps over the model's own base colour.
//!
//! The bake runs on the tool device the request names. The CPU is the reference and the
//! default (`auto` keeps it, since the GPU's maps are only held to it within a tolerance and
//! the files are committed); `--gpu` bakes about twenty times faster.

use std::path::{Path, PathBuf};

use ackee_asset::ModelData;
use ackee_bake::mesh_maps::{BakeMesh, MeshMapSettings, MeshMaps, bake_maps_with_cage_on};
use ackee_gpu_jobs::ToolDevice;
use ackee_scene::format::{MaterialDesc, MeshMapImport};
use glam::{Mat3, Mat4, Vec2, Vec3};

use crate::{ImportError, ImportSettings};

/// Every primitive of a model as one mesh in the model's space: positions placed by their
/// node transforms, normals turned with them, the first UV set.
pub fn bake_mesh(model: &ModelData) -> BakeMesh {
    let mut mesh = BakeMesh::default();
    for primitive in &model.primitives {
        let transform = Mat4::from_cols_array_2d(&primitive.transform);
        let normals = Mat3::from_mat4(transform).inverse().transpose();
        let source = &primitive.mesh;
        let base = mesh.positions.len() as u32;
        let count = source.positions.len();
        mesh.positions.extend(
            source
                .positions
                .iter()
                .map(|&p| transform.transform_point3(Vec3::from(p))),
        );
        mesh.normals.extend((0..count).map(|v| {
            let n = source.normals.get(v).copied().unwrap_or([0.0, 1.0, 0.0]);
            (normals * Vec3::from(n)).normalize_or(Vec3::Y)
        }));
        mesh.uvs.extend(
            (0..count).map(|v| Vec2::from(source.uvs.get(v).copied().unwrap_or([0.0, 0.0]))),
        );
        match source.indices.is_empty() {
            true => mesh.indices.extend(base..base + count as u32),
            false => mesh.indices.extend(source.indices.iter().map(|i| i + base)),
        }
    }
    mesh
}

/// What baking wrote, before it is on disk: files by path, and notes for the import's
/// warnings.
#[derive(Debug)]
pub struct BakedFiles {
    pub files: Vec<(PathBuf, Vec<u8>)>,
    pub notes: Vec<String>,
    /// The settings with the high-poly and cage paths as the model's settings record them.
    pub recorded: MeshMapImport,
}

fn png(width: u32, height: u32, rgba8: Vec<u8>) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(
        image::ImageBuffer::from_raw(width, height, rgba8).expect("sized by the bake"),
    )
    .write_to(&mut out, image::ImageFormat::Png)
    .expect("writing a PNG into memory cannot fail");
    out.into_inner()
}

/// The position map as 16-bit RGB over the covered texels' box, which the notes give.
fn position_png(maps: &MeshMaps) -> (Vec<u8>, Vec3, Vec3) {
    let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (p, covered) in maps.position.iter().zip(&maps.coverage) {
        if *covered {
            low = low.min(Vec3::from(*p));
            high = high.max(Vec3::from(*p));
        }
    }
    if low.x > high.x {
        (low, high) = (Vec3::ZERO, Vec3::ONE);
    }
    let extent = (high - low).max(Vec3::splat(1e-6));
    let values: Vec<u16> = maps
        .position
        .iter()
        .zip(&maps.coverage)
        .flat_map(|(p, covered)| {
            let t = ((Vec3::from(*p) - low) / extent).clamp(Vec3::ZERO, Vec3::ONE);
            let q = |v: f32| (v * 65535.0).round() as u16;
            [q(t.x), q(t.y), q(t.z), if *covered { u16::MAX } else { 0 }]
        })
        .collect();
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba16(
        image::ImageBuffer::from_raw(maps.width, maps.height, values).expect("sized by the bake"),
    )
    .write_to(&mut out, image::ImageFormat::Png)
    .expect("writing a PNG into memory cannot fail");
    (out.into_inner(), low, high)
}

/// Reads a model the import's way (its scale and up axis) as one mesh.
fn read_mesh(path: &Path, settings: &ImportSettings) -> Result<BakeMesh, ImportError> {
    let reading = ImportSettings {
        scale: settings.scale,
        up_axis: settings.up_axis,
        ..ImportSettings::default()
    };
    let source = crate::read_source(path, &reading)?;
    Ok(bake_mesh(&source.model))
}

/// Bakes the maps `request` asks for onto `low` (the imported model), naming the files after
/// `stem` in `into`. `model_path` is where the model goes, which relative paths in `request`
/// are relative to.
#[allow(clippy::too_many_arguments)]
pub fn bake(
    low: &ModelData,
    request: &MeshMapImport,
    settings: &ImportSettings,
    model_path: &Path,
    into: &Path,
    stem: &str,
    asset_root: &Path,
    device: ToolDevice,
) -> Result<BakedFiles, ImportError> {
    if request.high_poly.trim().is_empty() {
        return Err(ImportError::unsupported(
            model_path,
            "mesh maps need a high-poly model to bake from",
        ));
    }
    let high_path = crate::resolve_source(model_path, &request.high_poly);
    let mut recorded = request.clone();
    recorded.high_poly = crate::source_reference(model_path, &high_path);
    let high = read_mesh(&high_path, settings)?;
    let cage = match &request.cage {
        Some(cage) if !cage.trim().is_empty() => {
            let path = crate::resolve_source(model_path, cage);
            recorded.cage = Some(crate::source_reference(model_path, &path));
            Some(read_mesh(&path, settings)?)
        }
        _ => {
            recorded.cage = None;
            None
        }
    };
    let low_mesh = bake_mesh(low);
    if low_mesh.uvs.iter().all(|uv| *uv == Vec2::ZERO) {
        return Err(ImportError::unsupported(
            model_path,
            "the model has no UVs to bake maps onto",
        ));
    }
    let size = request.size.clamp(16, 8192);
    let map_settings = MeshMapSettings {
        width: size,
        height: size,
        ray_distance: request.ray_distance.max(1e-5),
        ao_rays: request.ao_rays.max(1),
        ao_distance: request.ao_distance.max(1e-5),
        ..MeshMapSettings::default()
    };
    let started = std::time::Instant::now();
    let (maps, ran) = bake_maps_with_cage_on(
        &low_mesh,
        cage.as_ref(),
        &high,
        &map_settings,
        device,
        false,
    )
    .map_err(|e| ImportError::unsupported(model_path, e))?;
    let covered = maps.coverage.iter().filter(|c| **c).count();
    let mut baked = BakedFiles {
        files: Vec::new(),
        notes: vec![format!(
            "baked {size}² maps from `{}` in {:.0} ms on the {}: {covered} of {} texels met \
             the high-poly mesh",
            high_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            started.elapsed().as_secs_f64() * 1000.0,
            if ran.on_gpu() { "GPU" } else { "CPU" },
            size * size
        )],
        recorded,
    };
    if covered == 0 {
        baked.notes.push(
            "no texel's ray met the high-poly mesh: is it where the model is, and is the ray \
             distance (or the cage) far enough out?"
                .into(),
        );
    }
    let name = |map: &str| format!("{stem}_{map}.png");
    let mut material = MaterialDesc {
        base_color: low
            .materials
            .first()
            .map_or([1.0; 4], |m| m.base_color_factor),
        ..MaterialDesc::default()
    };
    // Named before they are written: from the destination's canonical path, as a file there
    // would canonicalize.
    let dir = crate::canonical(into);
    let reference = |file: &str| crate::asset_reference(asset_root, &dir.join(file));
    if request.normal {
        baked.files.push((
            into.join(name("normal")),
            png(size, size, maps.normal_rgba8()),
        ));
        material.normal_map = Some(reference(&name("normal")));
    }
    if request.ambient_occlusion {
        baked.files.push((
            into.join(name("ao")),
            png(size, size, MeshMaps::grey_rgba8(&maps.ao)),
        ));
        material.occlusion_map = Some(reference(&name("ao")));
    }
    if request.thickness {
        baked.files.push((
            into.join(name("thickness")),
            png(size, size, MeshMaps::grey_rgba8(&maps.thickness)),
        ));
    }
    if request.curvature {
        baked.files.push((
            into.join(name("curvature")),
            png(size, size, MeshMaps::grey_rgba8(&maps.curvature)),
        ));
    }
    if request.position {
        let (bytes, low, high) = position_png(&maps);
        baked.files.push((into.join(name("position")), bytes));
        baked.notes.push(format!(
            "`{}` holds positions from {low} to {high}, 16 bits a channel",
            name("position")
        ));
    }
    if material.normal_map.is_some() || material.occlusion_map.is_some() {
        let file = format!("{stem}_baked.material.ron");
        baked.files.push((
            into.join(&file),
            material.to_ron().replace("\r\n", "\n").into_bytes(),
        ));
        baked.notes.push(format!(
            "`{file}` wears the baked normal and occlusion maps over the model's base colour"
        ));
    }
    Ok(baked)
}

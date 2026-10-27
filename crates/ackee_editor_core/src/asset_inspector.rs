//! What an asset in the content browser is and what it costs: a model's settings file as a
//! form to edit, its import report, its levels of detail with their triangle counts, its cooked
//! size and the memory its textures take on each tier; a texture's size, its block format and
//! its memory; and the problems an import can leave behind, for the Problems panel.
//!
//! The costs are the cook's own arithmetic: the block format a texture gets is the one
//! [`TextureUsage::encoding`] picks, its memory is [`TextureEncoding::level_bytes`] summed down
//! the mip chain, and a model's cooked size is [`ackee_engine::asset::cooked::encode_model`]'s
//! length. Nothing here guesses at what the cook will do; it asks the same code.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{
    CookedTexture, ModelData, SourceImage, SourceTexels, TextureEncoding, TextureProcessing,
    TextureUsage, mip_level_count,
};
/// The largest texture a Downlevel (WebGL2-class) GPU is guaranteed to take on a side:
/// `wgpu::Limits::downlevel_webgl2_defaults().max_texture_dimension_2d`. One number with the
/// import report's and the Limits page's (`texture-size`).
pub use ackee_engine::import_report::DOWNLEVEL_MAX_TEXTURE;
use ackee_engine::import_report::{ImportReport, LARGE_TEXTURE, LICENCE_FILE};
use ackee_engine::scene::format::{ImportSettings, ModelSettings};
use ackee_engine::scene::texture_settings::TextureSettings;

use crate::editor::Editor;
use crate::history::Edit;

/// What a texture of a size is worth saying before it is used.
pub fn texture_warnings(width: u32, height: u32) -> Vec<String> {
    let mut warnings = Vec::new();
    if width > LARGE_TEXTURE || height > LARGE_TEXTURE {
        warnings.push(format!(
            "{width} x {height}: over {LARGE_TEXTURE} on a side, which costs more memory than \
             almost anything on screen is worth"
        ));
    } else if width > DOWNLEVEL_MAX_TEXTURE || height > DOWNLEVEL_MAX_TEXTURE {
        warnings.push(format!(
            "{width} x {height}: over the {DOWNLEVEL_MAX_TEXTURE} on a side a Downlevel \
             (WebGL2-class) GPU takes (see Limits: {})",
            ackee_engine::limits::link("texture-size"),
        ));
    }
    if !(width.is_multiple_of(4) && height.is_multiple_of(4)) {
        warnings.push(format!(
            "{width} x {height} is not a multiple of four, so it cannot be block-compressed \
             and cooks to RGBA8 at four times the memory"
        ));
    }
    warnings
}

/// A texture on one tier: the format it is stored in, the size it is drawn at, and what it
/// takes in video memory with its mips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierCost {
    pub tier: &'static str,
    pub encoding: TextureEncoding,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// The name of an encoding as a person reads it: `BC7`, `BC5`, `RGBA8`. Taken from the
/// variant's own name, so a format the cook learns is named here without a change.
pub fn encoding_label(encoding: TextureEncoding) -> String {
    format!("{encoding:?}").to_uppercase()
}

/// What a `width` × `height` texture used as `usage` costs on each tier: the Full tier with
/// block compression, and the Downlevel tier, which is limited to
/// [`DOWNLEVEL_MAX_TEXTURE`] on a side and has its blocks decoded to RGBA8 where the GPU has no
/// BC formats (WebGL2 has none).
pub fn texture_cost(width: u32, height: u32, usage: TextureUsage) -> [TierCost; 2] {
    texture_cost_with(
        width,
        height,
        usage,
        &TextureSettings::default(),
        TexelKind::default(),
    )
}

/// What a texture's header says about its texels: all the cook's choice of block format needs
/// to know beyond its size, its use and its settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TexelKind {
    /// Floating point, linear light: an EXR or an `.hdr`.
    pub float: bool,
    /// The file has an alpha channel. The cook looks at the texels, and to it a channel that
    /// is all ones is opaque; from the header alone, a channel is taken to mean alpha.
    pub alpha: bool,
}

impl TexelKind {
    /// Reads a texture's header, not its pixels.
    pub fn of(path: &Path) -> Self {
        use image::ImageDecoder;
        let decoder = image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .ok()
            .and_then(|reader| reader.into_decoder().ok());
        let Some(decoder) = decoder else {
            return Self::default();
        };
        let color = decoder.color_type();
        Self {
            float: matches!(color, image::ColorType::Rgb32F | image::ColorType::Rgba32F),
            alpha: color.has_alpha(),
        }
    }
}

/// The largest mip level of a `width` × `height` chain that fits `limit` on its longer side:
/// what a size limit leaves of a texture, which is halved, never resampled.
pub fn limited_size(width: u32, height: u32, limit: Option<u32>) -> (u32, u32) {
    let (mut w, mut h) = (width.max(1), height.max(1));
    if let Some(limit) = limit {
        while w.max(h) > limit.max(1) {
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
    }
    (w, h)
}

/// The block format the cook gives a texture, asked of the cook itself: a stand-in of four by
/// four texels of the same kind is cooked with the settings' processing, and its format is the
/// answer. The stand-in is whole blocks when the real top level is and a single texel when it
/// is not, so the rule about sizes is the cook's as well.
fn cooked_encoding(
    (width, height): (u32, u32),
    usage: TextureUsage,
    processing: &TextureProcessing,
    kind: TexelKind,
) -> TextureEncoding {
    let side: u32 = match width.is_multiple_of(4) && height.is_multiple_of(4) {
        true => 4,
        false => 1,
    };
    let texels = (side * side) as usize;
    let proxy = SourceImage {
        width: side,
        height: side,
        texels: match kind.float {
            true => {
                let alpha = if kind.alpha { 0.5 } else { 1.0 };
                SourceTexels::Rgba32F([0.5, 0.5, 0.5, alpha].repeat(texels))
            }
            false => {
                let alpha = if kind.alpha { 128 } else { 255 };
                SourceTexels::Rgba8([128, 128, 128, alpha].repeat(texels))
            }
        },
    };
    let processing = TextureProcessing {
        max_size: None,
        ..*processing
    };
    CookedTexture::cook_source(&proxy, usage, &processing, true).encoding
}

/// What a `width` × `height` texture used as `usage` costs on each tier with its settings
/// file applied: the Full tier's size limit and block format, and the Downlevel tier's limit
/// on top of the one it always has, with its blocks decoded.
pub fn texture_cost_with(
    width: u32,
    height: u32,
    usage: TextureUsage,
    settings: &TextureSettings,
    kind: TexelKind,
) -> [TierCost; 2] {
    let chain = |encoding: TextureEncoding, width: u32, height: u32| -> u64 {
        (0..mip_level_count(width, height))
            .map(|level| {
                let (w, h) = ((width >> level).max(1), (height >> level).max(1));
                encoding.level_bytes(w, h) as u64
            })
            .sum()
    };
    let processing = ackee_engine::texture_settings::processing(settings);
    let (full_w, full_h) = limited_size(width, height, settings.max_size.full);
    let full = cooked_encoding((full_w, full_h), usage, &processing, kind);
    let downlevel_limit = settings
        .max_size
        .downlevel
        .map_or(DOWNLEVEL_MAX_TEXTURE, |limit| {
            limit.min(DOWNLEVEL_MAX_TEXTURE)
        });
    let (small_w, small_h) = limited_size(full_w, full_h, Some(downlevel_limit));
    // A GPU without BC formats is given the levels decoded: half floats for a floating-point
    // format, bytes for the rest.
    let decoded = match full.is_float() {
        true => TextureEncoding::Rgba16f,
        false => TextureEncoding::Rgba8,
    };
    [
        TierCost {
            tier: "Full",
            encoding: full,
            width: full_w,
            height: full_h,
            bytes: chain(full, full_w, full_h),
        },
        TierCost {
            tier: "Downlevel",
            encoding: decoded,
            width: small_w,
            height: small_h,
            bytes: chain(decoded, small_w, small_h),
        },
    ]
}

/// What a texture file is used as, by its name, the way texture sets name their maps: a normal
/// map by `_nor`, `_normal` and the like, a data map by roughness, metalness, occlusion or
/// height, and anything else a colour map.
pub fn usage_by_name(path: &Path) -> TextureUsage {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let has = |suffixes: &[&str]| {
        suffixes
            .iter()
            .any(|s| name.ends_with(s) || name.contains(&format!("{s}_")))
    };
    if has(&[
        "_nor",
        "_nor_gl",
        "_nor_dx",
        "_normal",
        "_normalgl",
        "_normaldx",
        "_n",
    ]) {
        TextureUsage {
            normal: true,
            ..Default::default()
        }
    } else if has(&[
        "_rough",
        "_roughness",
        "_arm",
        "_orm",
        "_metal",
        "_metalness",
        "_metallic",
    ]) {
        TextureUsage {
            data: true,
            ..Default::default()
        }
    } else if has(&[
        "_ao",
        "_ambientocclusion",
        "_disp",
        "_displacement",
        "_height",
    ]) {
        // Read from red alone (Phase 75a), which `Small` stores as BC4.
        TextureUsage {
            mask: true,
            ..Default::default()
        }
    } else {
        TextureUsage {
            color: true,
            ..Default::default()
        }
    }
}

/// What a texture file is, as the inspector shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureInfo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// The file's format, as its name says: `PNG`, `JPEG`, `HDR`.
    pub format: String,
    pub file_bytes: u64,
    /// What it is taken to be used as, by its name.
    pub usage: TextureUsage,
    /// What its header says about its texels.
    pub kind: TexelKind,
    /// Its `<texture>.texture.ron`: `None` without one, or the reason it does not read.
    pub settings: Option<Result<TextureSettings, String>>,
    /// What it costs with its settings applied.
    pub tiers: [TierCost; 2],
    pub warnings: Vec<String>,
}

impl TextureInfo {
    /// The settings the cook applies: the file's, or none when it has none or it does not
    /// read (the cook refuses such a file, and a loose run ignores it).
    pub fn applied_settings(&self) -> TextureSettings {
        match &self.settings {
            Some(Ok(settings)) => settings.clone(),
            _ => TextureSettings::default(),
        }
    }

    /// What it would cost with `settings` instead, for a form being edited.
    pub fn cost_with(&self, settings: &TextureSettings) -> [TierCost; 2] {
        texture_cost_with(self.width, self.height, self.usage, settings, self.kind)
    }
}

/// A texture's settings file, if it has one: parsed, or why it does not parse.
pub fn read_texture_settings(texture: &Path) -> Option<Result<TextureSettings, String>> {
    let path = TextureSettings::path_for(texture);
    let text = std::fs::read_to_string(&path).ok()?;
    Some(TextureSettings::parse(&text, &path).map_err(|e| e.to_string()))
}

/// Reads a texture's header (not its pixels) and its settings file, and works out what it
/// costs.
pub fn inspect_texture(path: &Path) -> Result<TextureInfo, String> {
    let (width, height) =
        image::image_dimensions(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let usage = usage_by_name(path);
    let kind = TexelKind::of(path);
    let settings = read_texture_settings(path);
    let applied = match &settings {
        Some(Ok(settings)) => settings.clone(),
        _ => TextureSettings::default(),
    };
    Ok(TextureInfo {
        path: path.to_path_buf(),
        width,
        height,
        format: path
            .extension()
            .map(|e| match e.to_string_lossy().to_lowercase().as_str() {
                "jpg" | "jpeg" => "JPEG".to_owned(),
                other => other.to_uppercase(),
            })
            .unwrap_or_default(),
        file_bytes: std::fs::metadata(path).map_or(0, |m| m.len()),
        usage,
        kind,
        tiers: texture_cost_with(width, height, usage, &applied, kind),
        settings,
        warnings: texture_warnings(width, height),
    })
}

/// A texture as its settings make it, fitted into `side` pixels for a viewer: its channels
/// moved, a DirectX normal map's green turned over, and no larger than its Full tier's limit.
pub fn processed_texture(
    path: &Path,
    settings: &TextureSettings,
    side: u32,
) -> Result<ackee_engine::asset::ImageData, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let source = SourceImage::decode(path, &bytes).map_err(|e| e.to_string())?;
    let processing = ackee_engine::texture_settings::processing(settings);
    let source = match processing.channels.is_some() || processing.flip_green {
        true => source.remap(processing.channels, processing.flip_green),
        false => source,
    };
    let space = ackee_engine::texture_settings::color_space(settings)
        .unwrap_or_else(|| usage_by_name(path).color_space());
    let image = source.into_rgba8(space);
    let (limit_w, limit_h) = limited_size(image.width, image.height, settings.max_size.full);
    let fit = side.min(limit_w.max(limit_h)).max(1);
    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.rgba8)
        .ok_or("the image's size and its texels disagree")?;
    let shown = image::DynamicImage::ImageRgba8(buffer)
        .thumbnail(fit, fit)
        .into_rgba8();
    Ok(ackee_engine::asset::ImageData {
        width: shown.width(),
        height: shown.height(),
        rgba8: shown.into_raw(),
    })
}

/// A texture as the cook stores it, for the texture viewer (Phase 75f): its settings applied,
/// block-compressed as the cook would, with every mip level. A texture larger than `side`
/// on its longer side is cooked from the level that fits, so a 16K map opens in seconds; the
/// levels shown are then the cooked texture's from that one down.
pub fn cooked_levels(
    path: &Path,
    settings: &TextureSettings,
    usage: TextureUsage,
    side: u32,
) -> Result<CookedTexture, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let source = SourceImage::decode(path, &bytes).map_err(|e| e.to_string())?;
    let mut processing = ackee_engine::texture_settings::processing(settings);
    processing.max_size = Some(processing.max_size.map_or(side, |limit| limit.min(side)));
    Ok(CookedTexture::cook_source(
        &source,
        usage,
        &processing,
        true,
    ))
}

/// One mip level of a cooked texture as the viewer lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelInfo {
    pub level: usize,
    pub width: u32,
    pub height: u32,
    /// What the level takes on the GPU in its encoding.
    pub bytes: usize,
}

/// Every level of `texture`: its size and its bytes.
pub fn level_infos(texture: &CookedTexture) -> Vec<LevelInfo> {
    (0..texture.levels.len())
        .map(|level| {
            let (width, height) = texture.level_size(level);
            LevelInfo {
                level,
                width,
                height,
                bytes: texture.levels[level].len(),
            }
        })
        .collect()
}

/// One level of a cooked texture decoded as a GPU samples it, one channel of it as
/// [`isolate_channel`] shows it.
pub fn level_view(
    texture: &CookedTexture,
    level: usize,
    channel: Channel,
) -> ackee_engine::asset::ImageData {
    let level = level.min(texture.levels.len().saturating_sub(1));
    isolate_channel(&texture.decode_level(level), channel)
}

/// One level of detail of a model, as the inspector counts it.
#[derive(Debug, Clone, PartialEq)]
pub struct LodCost {
    /// 0 for the model itself.
    pub level: usize,
    /// The file drawn at this level, relative to the asset root.
    pub model: String,
    /// The share of the screen's height at or above which the level is used.
    pub screen_size: f32,
    pub triangles: usize,
    pub vertices: usize,
    /// Why the level's file could not be read, when it could not.
    pub error: Option<String>,
}

/// One texture a model carries, and what it costs.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelTexture {
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub tiers: [TierCost; 2],
}

/// A model file as the asset inspector shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelAsset {
    /// Relative to the asset root.
    pub model: String,
    /// Its `<model>.model.ron`, or the defaults when it has none.
    pub settings: ModelSettings,
    /// Where it was imported from, when its settings say, and whether that file has changed
    /// since (`None` when the source cannot be read).
    pub source: Option<PathBuf>,
    pub source_changed: Option<bool>,
    pub report: ImportReport,
    pub lods: Vec<LodCost>,
    pub textures: Vec<ModelTexture>,
    /// The cooked model's size in bytes, textures included, as `ackee cook` writes it.
    pub cooked_bytes: u64,
}

impl ModelAsset {
    /// Texture memory on each tier, summed over the model's textures.
    pub fn texture_bytes(&self) -> [u64; 2] {
        self.textures.iter().fold([0, 0], |[full, down], texture| {
            [full + texture.tiers[0].bytes, down + texture.tiers[1].bytes]
        })
    }
}

fn triangles(model: &ModelData) -> (usize, usize) {
    model.primitives.iter().fold((0, 0), |(t, v), primitive| {
        let mesh = &primitive.mesh;
        let triangles = match mesh.indices.is_empty() {
            true => mesh.vertex_count() / 3,
            false => mesh.indices.len() / 3,
        };
        (t + triangles, v + mesh.vertex_count())
    })
}

/// What each of a model's images is used as, from the materials that sample it.
fn image_usages(model: &ModelData) -> Vec<TextureUsage> {
    let mut usages = vec![TextureUsage::default(); model.images.len()];
    let mut mark = |texture: &Option<ackee_engine::asset::TextureRef>, usage: TextureUsage| {
        if let Some(texture) = texture
            && let Some(slot) = usages.get_mut(texture.image)
        {
            *slot = slot.merge(usage);
        }
    };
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
    for material in &model.materials {
        mark(&material.base_color_texture, color);
        mark(&material.emissive_texture, color);
        mark(&material.normal_texture, normal);
        mark(&material.metallic_roughness_texture, data);
        mark(&material.occlusion_texture, data);
    }
    usages
        .into_iter()
        .map(|usage| match usage.is_material() {
            true => usage,
            false => color,
        })
        .collect()
}

/// Reads a model and works out everything the asset inspector shows about it. Free of the
/// editor, so the inspector can run it on a worker thread: a model of a million triangles
/// takes a moment to load and encode.
pub fn inspect_model_file(asset_root: &Path, model: &Path) -> Result<ModelAsset, String> {
    let relative = ackee_project::relative_to(model, asset_root)
        .ok_or_else(|| format!("`{}` is outside the asset directory", model.display()))?;
    let data = ackee_engine::asset::load_gltf(model).map_err(|e| e.to_string())?;
    let settings_path = ModelSettings::path_for(model);
    let settings = match std::fs::read_to_string(&settings_path) {
        Ok(text) => ModelSettings::parse(&text, &settings_path).map_err(|e| e.to_string())?,
        Err(_) => ModelSettings::default(),
    };
    let (source, source_changed) = match &settings.import {
        Some(import) => (
            Some(ackee_import::resolve_source(model, &import.source)),
            ackee_import::source_changed(model),
        ),
        None => (None, None),
    };
    let mut report = ImportReport::of_model(model, Some(asset_root), &data);
    report.file = relative.clone();

    let (tris, verts) = triangles(&data);
    let mut lods = Vec::new();
    if settings.lods.is_empty() {
        lods.push(LodCost {
            level: 0,
            model: relative.clone(),
            screen_size: 1.0,
            triangles: tris,
            vertices: verts,
            error: None,
        });
    }
    for (level, lod) in settings.lods.iter().enumerate() {
        let (file, counted) = match &lod.model {
            None => (relative.clone(), Ok((tris, verts))),
            Some(file) => (
                file.clone(),
                ackee_engine::asset::load_gltf(asset_root.join(file))
                    .map(|m| triangles(&m))
                    .map_err(|e| e.to_string()),
            ),
        };
        let (triangles, vertices, error) = match counted {
            Ok((t, v)) => (t, v, None),
            Err(error) => (0, 0, Some(error)),
        };
        lods.push(LodCost {
            level,
            model: file,
            screen_size: lod.screen_size,
            triangles,
            vertices,
            error,
        });
    }

    let usages = image_usages(&data);
    let textures = data
        .images
        .iter()
        .zip(usages)
        .enumerate()
        .map(|(index, (image, usage))| ModelTexture {
            label: format!("image {index}"),
            width: image.width(),
            height: image.height(),
            tiers: texture_cost(image.width(), image.height(), usage),
        })
        .collect();

    Ok(ModelAsset {
        model: relative,
        cooked_bytes: report.cooked_bytes,
        settings,
        source,
        source_changed,
        report,
        lods,
        textures,
    })
}

/// A byte count as a person reads it.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

impl Editor {
    /// Writes a model's `<model>.model.ron` as an undo step.
    pub fn save_model_settings(
        &mut self,
        model: &Path,
        settings: &ModelSettings,
    ) -> Result<(), String> {
        let path = ModelSettings::path_for(model);
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the model is outside the asset directory".to_owned())?
            .to_path_buf();
        // Written back through the parser's own check, so a form cannot save a file the cook
        // would refuse.
        let text = settings.to_ron();
        ModelSettings::parse(&text, &path).map_err(|e| e.to_string())?;
        let before = std::fs::read_to_string(&path).ok();
        let name = model
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(text),
            },
            &format!("Model Settings of {name}"),
            None,
        )?;
        self.forget_file_caches();
        Ok(())
    }

    /// Saves a model's settings and, when what they say about its import changed, imports it
    /// again with them: one undo step either way. Returns whether it reimported.
    pub fn apply_model_settings(
        &mut self,
        model: &Path,
        settings: &ModelSettings,
    ) -> Result<bool, String> {
        let path = ModelSettings::path_for(model);
        let old = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| ModelSettings::parse(&text, &path).ok())
            .unwrap_or_default();
        let reimport = settings.import.is_some() && import_changed(&old.import, &settings.import);
        let first = self.history.next_id();
        self.save_model_settings(model, settings)?;
        if reimport {
            if let Err(error) = self.reimport_model(model) {
                // The settings stay saved; saying why the model did not follow is enough.
                self.history.seal();
                return Err(format!("saved the settings, but {error}"));
            }
            let steps = (self.history.next_id() - first) as usize;
            let name = model
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.history
                .combine_last(steps, format!("Reimport {name} with New Settings"));
        }
        self.history.seal();
        Ok(reimport)
    }
}

impl Editor {
    /// Writes a texture's `<texture>.texture.ron` as an undo step, or removes it with `None`.
    /// Default settings are still written, as `()`: a file that says nothing is what
    /// **Create Settings** makes, for the form to fill in.
    pub fn save_texture_settings(
        &mut self,
        texture: &Path,
        settings: Option<&TextureSettings>,
    ) -> Result<(), String> {
        self.require_editing()?;
        let path = TextureSettings::path_for(texture);
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the texture is outside the asset directory".to_owned())?
            .to_path_buf();
        let after = match settings {
            Some(settings) => {
                settings.validate()?;
                let text = settings.to_ron() + "\n";
                // Read back through the parser, so the form cannot save a file the cook
                // would refuse.
                TextureSettings::parse(&text, &path).map_err(|e| e.to_string())?;
                Some(text)
            }
            None => None,
        };
        let before = std::fs::read_to_string(&path).ok();
        if before == after {
            return Ok(());
        }
        let name = texture
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let label = match (&before, &after) {
            (None, Some(_)) => format!("Create Texture Settings of {name}"),
            (Some(_), None) => format!("Remove Texture Settings of {name}"),
            _ => format!("Texture Settings of {name}"),
        };
        self.perform(
            Edit::File {
                path: relative,
                before,
                after,
            },
            &label,
            None,
        )?;
        self.history.seal();
        Ok(())
    }
}

/// Whether two import sections differ in anything a reimport would act on (the recorded hash
/// is the importer's to write).
fn import_changed(old: &Option<ImportSettings>, new: &Option<ImportSettings>) -> bool {
    let strip = |settings: &Option<ImportSettings>| {
        settings.clone().map(|mut s| {
            s.source_hash.clear();
            s
        })
    };
    strip(old) != strip(new)
}

/// Opens a file in the program the system gives its kind: an FBX in the modelling tool, an
/// image in the image editor.
pub fn open_in_default_app(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("`{}` is not there", path.display()));
    }
    let mut command = if cfg!(target_os = "windows") {
        // `start` is a shell built-in; its first quoted argument is a window title.
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]).arg(path);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open `{}`: {e}", path.display()))
}

/// What kind of trouble an asset is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemKind {
    /// An imported model that no `LICENSES.md` above it names.
    NoLicence,
    /// A texture over the size a tier takes.
    Oversized,
    /// A material that names a texture, or a model settings file that names a material,
    /// which is not there.
    MissingMap,
    /// A texture whose size is not a multiple of four, so it cannot be block-compressed.
    NotMultipleOfFour,
}

impl ProblemKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoLicence => "no licence",
            Self::Oversized => "too large",
            Self::MissingMap => "missing map",
            Self::NotMultipleOfFour => "not a multiple of four",
        }
    }

    /// Whether it stops something working, rather than costing something.
    pub fn is_error(self) -> bool {
        matches!(self, Self::MissingMap)
    }
}

/// One problem with one asset, for the Problems panel.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AssetProblem {
    /// The asset to jump to.
    pub path: PathBuf,
    pub kind: ProblemKind,
    pub message: String,
}

/// How many files a scan looks at, which no project should reach.
const MAX_SCANNED: usize = 20_000;

/// Looks through the asset directory for the problems imports leave: imported models no
/// licence file names, textures too large for a tier or not a multiple of four (which read
/// only the image's header), and materials and model settings that name files that are not
/// there. Free of the editor, so the Problems panel runs it on a worker thread.
pub fn scan_asset_problems(asset_root: &Path) -> Vec<AssetProblem> {
    let mut problems = Vec::new();
    let mut stack = vec![asset_root.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
                continue;
            }
            seen += 1;
            if seen > MAX_SCANNED {
                return problems;
            }
            let lower = name.to_lowercase();
            if lower.ends_with(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX) {
                model_problems(asset_root, &path, &mut problems);
            } else if lower.ends_with(".material.ron") {
                missing_maps(asset_root, &path, &mut problems);
            } else if crate::import::SourceKind::of(&path) == Some(crate::import::SourceKind::Image)
                && let Ok((width, height)) = image::image_dimensions(&path)
            {
                texture_problems(&path, width, height, &mut problems);
            }
        }
    }
    problems.sort();
    problems
}

fn texture_problems(path: &Path, width: u32, height: u32, out: &mut Vec<AssetProblem>) {
    if width > DOWNLEVEL_MAX_TEXTURE || height > DOWNLEVEL_MAX_TEXTURE {
        let tier = match width > LARGE_TEXTURE || height > LARGE_TEXTURE {
            true => format!("over {LARGE_TEXTURE}, the most worth drawing on the Full tier"),
            false => format!("over the {DOWNLEVEL_MAX_TEXTURE} a Downlevel GPU takes"),
        };
        out.push(AssetProblem {
            path: path.to_path_buf(),
            kind: ProblemKind::Oversized,
            message: format!("{width} x {height}: {tier}"),
        });
    }
    if !(width.is_multiple_of(4) && height.is_multiple_of(4)) {
        out.push(AssetProblem {
            path: path.to_path_buf(),
            kind: ProblemKind::NotMultipleOfFour,
            message: format!(
                "{width} x {height} is not a multiple of four, so it cooks uncompressed"
            ),
        });
    }
}

/// An imported model with no credit, or a settings file naming a material that is not there.
fn model_problems(asset_root: &Path, settings_path: &Path, out: &mut Vec<AssetProblem>) {
    let Some(model) = settings_path
        .to_str()
        .and_then(|s| s.strip_suffix(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX))
        .map(PathBuf::from)
    else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(settings_path) else {
        return;
    };
    let Ok(settings) = ModelSettings::parse(&text, settings_path) else {
        return;
    };
    let Some(import) = settings.import else {
        return;
    };
    if !is_credited(asset_root, &model) {
        out.push(AssetProblem {
            path: model.clone(),
            kind: ProblemKind::NoLicence,
            message: format!(
                "imported, and no `{LICENCE_FILE}` above it names it: fill in its licence \
                 when importing, or add its line by hand"
            ),
        });
    }
    for (slot, material) in &import.materials {
        if !asset_root.join(material).is_file() {
            out.push(AssetProblem {
                path: model.clone(),
                kind: ProblemKind::MissingMap,
                message: format!(
                    "its material slot `{slot}` maps to `{material}`, which is not there"
                ),
            });
        }
    }
}

/// Whether the `LICENSES.md` `ackee import` would read for a model names it.
pub fn is_credited(asset_root: &Path, model: &Path) -> bool {
    let Some(name) = model.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return false;
    };
    let mut dir = model.parent();
    while let Some(folder) = dir {
        if let Ok(text) = std::fs::read_to_string(folder.join(LICENCE_FILE)) {
            return text.contains(&name);
        }
        if folder == asset_root || !folder.starts_with(asset_root) {
            break;
        }
        dir = folder.parent();
    }
    false
}

/// The textures a material names that are not in the asset directory.
fn missing_maps(asset_root: &Path, material: &Path, out: &mut Vec<AssetProblem>) {
    let Ok(text) = std::fs::read_to_string(material) else {
        return;
    };
    let Ok(value) = ron::from_str::<ron::Value>(&text) else {
        return;
    };
    let mut named = Vec::new();
    collect_image_paths(&value, &mut named);
    for texture in named {
        if !asset_root.join(&texture).is_file() {
            out.push(AssetProblem {
                path: material.to_path_buf(),
                kind: ProblemKind::MissingMap,
                message: format!("names `{texture}`, which is not there"),
            });
        }
    }
}

/// Every string in a RON value that names an image file.
fn collect_image_paths(value: &ron::Value, out: &mut Vec<String>) {
    match value {
        ron::Value::String(text) => {
            if crate::import::SourceKind::of(Path::new(text))
                == Some(crate::import::SourceKind::Image)
            {
                out.push(text.clone());
            }
        }
        ron::Value::Seq(items) => items.iter().for_each(|item| collect_image_paths(item, out)),
        ron::Value::Map(map) => map
            .iter()
            .for_each(|(_, item)| collect_image_paths(item, out)),
        ron::Value::Option(Some(inner)) => collect_image_paths(inner, out),
        _ => {}
    }
}

/// One channel of a texture, or all of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Rgba,
    R,
    G,
    B,
    A,
}

impl Channel {
    pub const ALL: [Self; 5] = [Self::Rgba, Self::R, Self::G, Self::B, Self::A];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rgba => "RGBA",
            Self::R => "R",
            Self::G => "G",
            Self::B => "B",
            Self::A => "A",
        }
    }
}

/// An image showing one channel as grey (or the image as it is, for [`Channel::Rgba`]), so a
/// packed occlusion-roughness-metallic map can be read a map at a time.
pub fn isolate_channel(
    image: &ackee_engine::asset::ImageData,
    channel: Channel,
) -> ackee_engine::asset::ImageData {
    let index = match channel {
        Channel::Rgba => return image.clone(),
        Channel::R => 0,
        Channel::G => 1,
        Channel::B => 2,
        Channel::A => 3,
    };
    let rgba8 = image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|texel| {
            let value = texel[index];
            [value, value, value, 255]
        })
        .collect();
    ackee_engine::asset::ImageData {
        width: image.width,
        height: image.height,
        rgba8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_costs_what_the_cook_makes_of_it() {
        let color = usage_by_name(Path::new("rock_diff.png"));
        assert!(color.color && !color.normal);
        assert!(usage_by_name(Path::new("rock_nor_gl.png")).normal);
        assert!(usage_by_name(Path::new("Rock_Roughness.png")).data);

        let [full, downlevel] = texture_cost(1024, 1024, color);
        assert_eq!(full.encoding, TextureEncoding::Bc7);
        // BC7 is a byte a texel, and a full mip chain adds a third.
        assert_eq!(
            full.bytes,
            (0..11).map(|l| (1024u64 >> l).max(4).pow(2)).sum::<u64>()
        );
        assert_eq!(downlevel.encoding, TextureEncoding::Rgba8);
        assert_eq!(
            downlevel.bytes,
            (0..11)
                .map(|l| (1024u64 >> l).max(1).pow(2) * 4)
                .sum::<u64>()
        );

        let [big, small] = texture_cost(8192, 4096, color);
        assert_eq!((big.width, big.height), (8192, 4096));
        assert_eq!((small.width, small.height), (2048, 1024));

        // A size that is not a multiple of four cannot be block-compressed.
        assert_eq!(
            texture_cost(30, 30, color)[0].encoding,
            TextureEncoding::Rgba8
        );
        assert_eq!(texture_warnings(30, 30).len(), 1);
        assert_eq!(texture_warnings(8192, 8192).len(), 1);
        assert!(texture_warnings(512, 512).is_empty());
        assert_eq!(human_bytes(1536), "1.5 KiB");
    }

    #[test]
    fn channels_come_out_grey() {
        let image = ackee_engine::asset::ImageData {
            width: 1,
            height: 1,
            rgba8: vec![10, 20, 30, 40],
        };
        assert_eq!(isolate_channel(&image, Channel::G).rgba8, [20, 20, 20, 255]);
        assert_eq!(isolate_channel(&image, Channel::Rgba).rgba8, image.rgba8);
    }
}

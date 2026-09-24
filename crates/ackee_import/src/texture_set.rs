//! A folder of PBR texture maps, named the way Poly Haven, ambientCG, Substance and Quixel
//! name them, made into a material.
//!
//! [`detect`] reads the maps' names — `brick_wall_001_nor_gl_4k.png`,
//! `Bricks059_2K-JPG_NormalGL.jpg`, `Crate_BaseColor.png` — into [`TextureSet`]s, one per
//! set of maps sharing a name, keeping the largest resolution a set comes in unless told
//! otherwise. [`write_material`] turns a set into a `*.material.ron` beside copies of the maps
//! it uses:
//!
//! - separate roughness, metallic and occlusion maps are packed into one `<name>_orm.png` in
//!   glTF's order — occlusion in red, roughness in green, metallic in blue — which is what the
//!   engine's metallic-roughness slot (green and blue) and occlusion slot (red) read, so one
//!   texture serves both; an `_arm` or `_ORM` map already is that texture;
//! - an opacity map becomes the base colour's alpha, in `<name>_color.png`, and the material
//!   is masked;
//! - a DirectX normal map gets a settings file that turns its green the right way up;
//! - a displacement or height map becomes the material's height map, which parallax walks
//!   on the Full tier (0 deepest, 1 the surface, as the sources paint it).
//!
//! The editor's import dialog and asset library call these; `ackee import` does for a folder.
//! Everything is deterministic: the same maps and the same request write the same bytes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_asset::{SourceImage, SourceTexels, TEXTURE_EXTENSIONS};
use ackee_scene::format::{MaterialDesc, MaterialTemplate};
use ackee_scene::texture_settings::TextureSettings;

use crate::ImportError;

/// What a map in a texture set is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MapKind {
    /// Base colour, albedo or diffuse: sRGB colour.
    BaseColor,
    /// A tangent-space normal map the OpenGL (and glTF) way up: green points up the texture.
    Normal,
    /// A normal map the DirectX way up: green points down the texture.
    NormalDirectX,
    Roughness,
    Metallic,
    /// Ambient occlusion.
    Occlusion,
    /// Occlusion, roughness and metallic packed in red, green and blue (`_arm`, `_ORM`).
    OcclusionRoughnessMetallic,
    /// Displacement or height: 0 the deepest point, 1 the surface.
    Height,
    /// Coverage: what becomes the base colour's alpha.
    Opacity,
    Emissive,
}

impl MapKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::BaseColor => "base colour",
            Self::Normal => "normal (OpenGL)",
            Self::NormalDirectX => "normal (DirectX)",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
            Self::Occlusion => "ambient occlusion",
            Self::OcclusionRoughnessMetallic => "occlusion-roughness-metallic",
            Self::Height => "height",
            Self::Opacity => "opacity",
            Self::Emissive => "emissive",
        }
    }
}

/// The name endings each kind of map goes by, as lower-case words. Poly Haven writes
/// `_nor_gl`, ambientCG `_NormalGL`, Substance `_BaseColor` and `_OcclusionRoughnessMetallic`,
/// Quixel `_Albedo`; words are split at `_`, `-`, spaces and dots, so `nor_gl`, `nor-gl` and
/// `Nor GL` are the same ending, and matching ignores case.
const SUFFIXES: &[(&[&str], MapKind)] = &[
    (&["diff"], MapKind::BaseColor),
    (&["diffuse"], MapKind::BaseColor),
    (&["col"], MapKind::BaseColor),
    (&["color"], MapKind::BaseColor),
    (&["colour"], MapKind::BaseColor),
    (&["basecolor"], MapKind::BaseColor),
    (&["base", "color"], MapKind::BaseColor),
    (&["basecolour"], MapKind::BaseColor),
    (&["albedo"], MapKind::BaseColor),
    (&["nor", "gl"], MapKind::Normal),
    (&["normalgl"], MapKind::Normal),
    (&["normal", "gl"], MapKind::Normal),
    (&["normal"], MapKind::Normal),
    (&["nrm"], MapKind::Normal),
    (&["nor", "dx"], MapKind::NormalDirectX),
    (&["normaldx"], MapKind::NormalDirectX),
    (&["normal", "dx"], MapKind::NormalDirectX),
    (&["rough"], MapKind::Roughness),
    (&["roughness"], MapKind::Roughness),
    (&["metal"], MapKind::Metallic),
    (&["metallic"], MapKind::Metallic),
    (&["metalness"], MapKind::Metallic),
    (&["ao"], MapKind::Occlusion),
    (&["mixed", "ao"], MapKind::Occlusion),
    (&["occlusion"], MapKind::Occlusion),
    (&["ambientocclusion"], MapKind::Occlusion),
    (&["ambient", "occlusion"], MapKind::Occlusion),
    (&["arm"], MapKind::OcclusionRoughnessMetallic),
    (&["orm"], MapKind::OcclusionRoughnessMetallic),
    (
        &["occlusionroughnessmetallic"],
        MapKind::OcclusionRoughnessMetallic,
    ),
    (
        &["occlusion", "roughness", "metallic"],
        MapKind::OcclusionRoughnessMetallic,
    ),
    (&["disp"], MapKind::Height),
    (&["displacement"], MapKind::Height),
    (&["height"], MapKind::Height),
    (&["opacity"], MapKind::Opacity),
    (&["emission"], MapKind::Emissive),
    (&["emissive"], MapKind::Emissive),
];

/// Words in a file name that say what format ambientCG saved it in (`_2K-JPG_`), which are
/// not part of the set's name.
const FORMAT_WORDS: &[&str] = &[
    "jpg", "jpeg", "png", "exr", "tif", "tiff", "tga", "webp", "dds",
];

/// What a file's name says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapName {
    pub kind: MapKind,
    /// The name of the set it belongs to, as written: `brick_wall_001`, `Bricks059`.
    pub set: String,
    /// The resolution its name gives, in thousands of texels: 2 for `_2k`.
    pub resolution: Option<u32>,
}

/// What a texture file's name says it is, or `None` for a file that is not an image or whose
/// name ends in none of the suffixes the libraries and tools use.
pub fn classify(path: &Path) -> Option<MapName> {
    read_name(path).map(|(name, _)| name)
}

/// [`classify`], and the words of the suffix that said so.
fn read_name(path: &Path) -> Option<(MapName, &'static [&'static str])> {
    if !ackee_asset::is_texture_file(path) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let words: Vec<&str> = stem
        .split(['_', '-', ' ', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    let mut resolution = None;
    let mut kept: Vec<&str> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        let lower = word.to_ascii_lowercase();
        // The first word is always the set's: a set may well be called `4k_tiles`.
        if index > 0 {
            if let Some(k) = resolution_of(&lower) {
                resolution = Some(resolution.map_or(k, |r: u32| r.max(k)));
                continue;
            }
            if FORMAT_WORDS.contains(&lower.as_str()) {
                continue;
            }
        }
        kept.push(word);
    }
    let lower: Vec<String> = kept.iter().map(|w| w.to_ascii_lowercase()).collect();
    let (suffix, kind) = SUFFIXES
        .iter()
        .filter(|(words, _)| {
            words.len() <= lower.len() && lower[lower.len() - words.len()..] == **words
        })
        .max_by_key(|(words, _)| words.len())?;
    let name = kept[..kept.len() - suffix.len()].join("_");
    let set = match name.is_empty() {
        // A file called `normal.png` belongs to the folder it is in.
        true => path.parent().and_then(Path::file_name).map_or_else(
            || "material".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        ),
        false => name,
    };
    Some((
        MapName {
            kind: *kind,
            set,
            resolution,
        },
        suffix,
    ))
}

/// `2k` is 2; anything else is not a resolution.
fn resolution_of(word: &str) -> Option<u32> {
    let digits = word.strip_suffix('k')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

/// How [`detect`] chooses among the maps it finds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectOptions {
    /// The resolution to use where a set comes in several, in thousands of texels (2 for
    /// `_2k`). `None`, or one the set does not have, is the largest it has.
    pub resolution: Option<u32>,
    /// Whether a map called plain `_Normal` is a DirectX one. It is from Unreal and from
    /// Substance's Unreal preset; from glTF exporters, Quixel and most else it is OpenGL, which
    /// is the default.
    pub normal_is_directx: bool,
}

/// A set of maps that make one material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureSet {
    /// The name the files share, as written: what the material is called unless told
    /// otherwise.
    pub name: String,
    /// The resolution chosen, in thousands of texels, when the names give one.
    pub resolution: Option<u32>,
    /// Every resolution the set's names give, smallest first.
    pub resolutions: Vec<u32>,
    /// The map used for each kind. A caller may take maps out, or change a normal map's kind,
    /// before [`write_material`].
    pub maps: BTreeMap<MapKind, PathBuf>,
    /// Files of the set that are not used, and why.
    pub unused: Vec<(PathBuf, String)>,
}

/// Groups image files into texture sets by name, in name order. Files whose names say
/// nothing about what they are belong to no set; [`classify`] tells a caller which those are.
pub fn detect(files: &[PathBuf], options: &DetectOptions) -> Vec<TextureSet> {
    let mut files: Vec<&PathBuf> = files.iter().collect();
    files.sort();
    files.dedup();
    let mut groups: BTreeMap<String, (String, Vec<Candidate>)> = BTreeMap::new();
    for file in files {
        let Some((mut map, suffix)) = read_name(file) else {
            continue;
        };
        if options.normal_is_directx && *suffix == ["normal"] {
            map.kind = MapKind::NormalDirectX;
        }
        groups
            .entry(map.set.to_ascii_lowercase())
            .or_insert_with(|| (map.set.clone(), Vec::new()))
            .1
            .push((map.kind, map.resolution, file));
    }
    groups
        .into_values()
        .map(|(name, maps)| choose(name, maps, options))
        .collect()
}

/// A file that may be one of a set's maps: what it is, the resolution its name gives, and
/// the file.
type Candidate<'a> = (MapKind, Option<u32>, &'a PathBuf);

/// Every set in a folder (not its subfolders).
pub fn detect_folder(dir: &Path, options: &DetectOptions) -> Result<Vec<TextureSet>, ImportError> {
    let entries = std::fs::read_dir(dir).map_err(|e| ImportError::io(dir, e))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| ImportError::io(dir, e))?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    Ok(detect(&files, options))
}

/// A set's maps chosen from what its files offer: one resolution, and one file a kind.
fn choose(name: String, maps: Vec<Candidate>, options: &DetectOptions) -> TextureSet {
    let mut resolutions: Vec<u32> = maps.iter().filter_map(|(_, r, _)| *r).collect();
    resolutions.sort_unstable();
    resolutions.dedup();
    let resolution = options
        .resolution
        .filter(|r| resolutions.contains(r))
        .or(resolutions.last().copied());
    let mut unused = Vec::new();
    let mut chosen: BTreeMap<MapKind, (u8, u8, PathBuf)> = BTreeMap::new();
    for (kind, file_resolution, file) in maps {
        if file_resolution.is_some() && file_resolution != resolution {
            unused.push((
                file.clone(),
                format!("another resolution ({}k)", file_resolution.unwrap_or(0)),
            ));
            continue;
        }
        // A map at the chosen resolution before one whose name gives none, and a lossless
        // file before a lossy one of the same map.
        let rank = (u8::from(file_resolution.is_none()), format_rank(file));
        match chosen.get(&kind) {
            Some((r0, r1, _)) if (*r0, *r1) <= rank => {
                unused.push((file.clone(), format!("a second {} map", kind.label())));
            }
            _ => {
                if let Some((_, _, previous)) = chosen.insert(kind, (rank.0, rank.1, file.clone()))
                {
                    unused.push((previous, format!("a second {} map", kind.label())));
                }
            }
        }
    }
    let mut maps: BTreeMap<MapKind, PathBuf> =
        chosen.into_iter().map(|(k, (_, _, p))| (k, p)).collect();
    // One normal map, and the OpenGL one where there are both: it needs no flip.
    if maps.contains_key(&MapKind::Normal)
        && let Some(file) = maps.remove(&MapKind::NormalDirectX)
    {
        unused.push((file, "the OpenGL normal map is used instead".into()));
    }
    // A packed map already holds what the separate ones would be packed into.
    if maps.contains_key(&MapKind::OcclusionRoughnessMetallic) {
        for kind in [MapKind::Occlusion, MapKind::Roughness, MapKind::Metallic] {
            if let Some(file) = maps.remove(&kind) {
                unused.push((
                    file,
                    "the packed occlusion-roughness-metallic map is used".into(),
                ));
            }
        }
    }
    unused.sort();
    TextureSet {
        name,
        resolution,
        resolutions,
        maps,
        unused,
    }
}

/// Lossless formats first: a map is packed and compressed again, and a JPEG has already lost
/// what it lost.
fn format_rank(path: &Path) -> u8 {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    TEXTURE_EXTENSIONS
        .iter()
        .position(|e| *e == extension && !matches!(extension.as_str(), "jpg" | "jpeg"))
        .map_or(u8::MAX, |p| p as u8)
}

/// Where [`write_material`] writes, and what it calls the material.
#[derive(Debug, Clone)]
pub struct MaterialRequest {
    /// The directory the material, the maps it uses and anything packed from them go into.
    pub into: PathBuf,
    /// The material's file name without `.material.ron`; the set's name when `None`.
    pub name: Option<String>,
    /// The directory the material's texture paths are relative to, as every material file's
    /// are: the folder of the project's startup scene. Found from the nearest `ackee.toml`
    /// when `None`, and `into` itself outside a project, as a model import finds it.
    pub asset_root: Option<PathBuf>,
    /// Replace files in the way that hold something else. Off, such a file stops the write
    /// before anything is written; a file that already holds exactly what would be written is
    /// never in the way, so writing the same set twice is harmless.
    pub overwrite: bool,
}

impl MaterialRequest {
    pub fn new(into: impl Into<PathBuf>) -> Self {
        Self {
            into: into.into(),
            name: None,
            asset_root: None,
            overwrite: false,
        }
    }
}

/// A written material.
#[derive(Debug, Clone)]
pub struct WrittenMaterial {
    /// The `*.material.ron`.
    pub material: PathBuf,
    /// What it holds.
    pub desc: MaterialDesc,
    /// Every file this write created or changed, the material last: what an editor's undo
    /// deletes. A file that already held exactly what would have been written, such as a map
    /// that was in the destination to begin with, is not among them.
    pub written: Vec<PathBuf>,
    /// What is worth telling the user: maps left out, and what was made of the rest.
    pub notes: Vec<String>,
}

/// Writes a set as a material: the maps it uses copied into `request.into` (a map already
/// there stays), separate occlusion, roughness and metallic maps packed into one, an opacity
/// map packed into the base colour's alpha, a settings file for a DirectX normal map, and the
/// `*.material.ron` naming them.
pub fn write_material(
    set: &TextureSet,
    request: &MaterialRequest,
) -> Result<WrittenMaterial, ImportError> {
    let into = &request.into;
    if set.maps.is_empty() {
        return Err(ImportError::unsupported(
            into,
            format!("the set `{}` has no maps", set.name),
        ));
    }
    std::fs::create_dir_all(into).map_err(|e| ImportError::io(into, e))?;
    let mut plan = Plan {
        into: into.clone(),
        dir: super::canonical(into),
        asset_root: match &request.asset_root {
            Some(root) => super::canonical(root),
            None => super::default_asset_root(into),
        },
        outputs: Vec::new(),
    };
    let name = request.name.clone().unwrap_or_else(|| set.name.clone());
    let map = |kind: MapKind| set.maps.get(&kind);
    let mut notes: Vec<String> = set
        .unused
        .iter()
        .map(|(file, why)| format!("`{}` is not used: {why}", display_name(file)))
        .collect();
    let mut desc = MaterialDesc::default();

    // Base colour, with the opacity map as its alpha when there is one.
    match (map(MapKind::BaseColor), map(MapKind::Opacity)) {
        (base, Some(opacity)) => {
            let base = base.map(|b| read_image(b)).transpose()?;
            let opacity = read_image(opacity)?;
            let colour = |channel| base.as_ref().map(|b| (b, channel, true));
            let packed = pack(
                &[colour(0), colour(1), colour(2), Some((&opacity, 0, false))],
                [1.0; 4],
            );
            let file = format!("{name}_color.png");
            desc.texture = Some(plan.add(&file, packed));
            desc.template = MaterialTemplate::Masked;
            notes.push(format!(
                "the opacity map is the base colour's alpha in `{file}`, and the material is \
                 masked"
            ));
        }
        (Some(base), None) => desc.texture = Some(plan.copy(base, None)?),
        (None, None) => {}
    }

    // The normal map, turned the right way up by its settings when it is DirectX's.
    if let Some(normal) = map(MapKind::Normal) {
        desc.normal_map = Some(plan.copy(normal, None)?);
    } else if let Some(normal) = map(MapKind::NormalDirectX) {
        let mut settings = settings_beside(normal)?.unwrap_or_default();
        settings.flip_green = true;
        desc.normal_map = Some(plan.copy(normal, Some(settings))?);
        notes.push(format!(
            "`{}` is a DirectX normal map; its settings file turns its green over",
            display_name(normal)
        ));
    }

    // Occlusion, roughness and metallic: one texture in glTF's order for both slots.
    let (occlusion, roughness, metallic) = (
        map(MapKind::Occlusion),
        map(MapKind::Roughness),
        map(MapKind::Metallic),
    );
    if let Some(orm) = map(MapKind::OcclusionRoughnessMetallic) {
        let file = plan.copy(orm, None)?;
        desc.metallic_roughness_map = Some(file.clone());
        desc.occlusion_map = Some(file);
        (desc.roughness, desc.metallic) = (1.0, 1.0);
    } else if roughness.is_some() || metallic.is_some() {
        let read = |file: Option<&PathBuf>| file.map(|f| read_image(f)).transpose();
        let (occlusion_image, roughness_image, metallic_image) =
            (read(occlusion)?, read(roughness)?, read(metallic)?);
        let packed = pack(
            &[
                grey(&occlusion_image),
                grey(&roughness_image),
                grey(&metallic_image),
                None,
            ],
            // No occlusion map is no occlusion, no roughness map leaves the factor to say
            // it, and no metallic map is no metal.
            [1.0, 1.0, 0.0, 1.0],
        );
        let file = format!("{name}_orm.png");
        let reference = plan.add(&file, packed);
        desc.metallic_roughness_map = Some(reference.clone());
        if occlusion.is_some() {
            desc.occlusion_map = Some(reference);
        }
        if roughness.is_some() {
            desc.roughness = 1.0;
        }
        if metallic.is_some() {
            desc.metallic = 1.0;
        }
        let packed: Vec<&str> = [
            occlusion.map(|_| "occlusion"),
            roughness.map(|_| "roughness"),
            metallic.map(|_| "metallic"),
        ]
        .into_iter()
        .flatten()
        .collect();
        notes.push(format!(
            "the {} maps are packed into `{file}` (occlusion in red, roughness in green, \
             metallic in blue)",
            packed.join(", ")
        ));
    } else if let Some(occlusion) = occlusion {
        // The occlusion slot reads red, which a grey map has.
        desc.occlusion_map = Some(plan.copy(occlusion, None)?);
    }

    if let Some(emissive) = map(MapKind::Emissive) {
        desc.emissive_map = Some(plan.copy(emissive, None)?);
        desc.emissive = [1.0; 3];
    }
    if let Some(height) = map(MapKind::Height) {
        desc.height_map = Some(plan.copy(height, None)?);
        notes.push(format!(
            "`{}` is the height map, {} UV units deep; parallax walks it on the Full tier",
            display_name(height),
            desc.height_scale
        ));
    }

    // Material files are written with `\n` line ends everywhere, so the bytes do not depend
    // on the machine that wrote them.
    let file = format!("{name}.material.ron");
    plan.add(&file, desc.to_ron().replace("\r\n", "\n").into_bytes());
    let material = into.join(file);

    // Nothing is written until everything that would be is known not to be in the way.
    let current = |path: &Path, bytes: &[u8]| std::fs::read(path).ok().as_deref() == Some(bytes);
    if !request.overwrite {
        for (path, bytes) in &plan.outputs {
            if path.exists() && !current(path, bytes) {
                return Err(ImportError::Exists { path: path.clone() });
            }
        }
    }
    let mut written = Vec::new();
    for (path, bytes) in &plan.outputs {
        if !current(path, bytes) {
            super::write(path, bytes)?;
            written.push(path.clone());
        }
    }
    Ok(WrittenMaterial {
        material,
        desc,
        written,
        notes,
    })
}

/// The files a material write will produce, in the order it produces them.
struct Plan {
    /// Where the files go, as the request named it.
    into: PathBuf,
    /// The same, canonical, for naming files relative to the asset root.
    dir: PathBuf,
    asset_root: PathBuf,
    outputs: Vec<(PathBuf, Vec<u8>)>,
}

impl Plan {
    /// What the material calls a file in the destination: relative to the asset root, with
    /// forward slashes.
    fn reference(&self, file: &str) -> String {
        super::relative_path(&self.asset_root, &self.dir.join(file))
            .filter(|relative| !relative.starts_with(".."))
            .unwrap_or_else(|| file.to_owned())
            .replace('\\', "/")
    }

    /// A file made here, by name in the destination.
    fn add(&mut self, file: &str, bytes: Vec<u8>) -> String {
        let path = self.into.join(file);
        self.outputs.retain(|(p, _)| *p != path);
        self.outputs.push((path, bytes));
        self.reference(file)
    }

    /// A map used as it is, copied in, with `settings` or else the settings file it already
    /// has.
    fn copy(
        &mut self,
        source: &Path,
        settings: Option<TextureSettings>,
    ) -> Result<String, ImportError> {
        let file = display_name(source);
        let bytes = std::fs::read(source).map_err(|e| ImportError::io(source, e))?;
        let settings = match settings {
            Some(settings) => Some(settings),
            None => settings_beside(source)?,
        };
        if let Some(settings) = settings.filter(|s| !s.is_default()) {
            let settings_file = display_name(&TextureSettings::path_for(Path::new(&file)));
            self.add(&settings_file, settings.to_ron().into_bytes());
        }
        Ok(self.add(&file, bytes))
    }
}

/// The settings file beside a map, if it has one.
fn settings_beside(map: &Path) -> Result<Option<TextureSettings>, ImportError> {
    let path = TextureSettings::path_for(map);
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| ImportError::io(&path, e))?;
    TextureSettings::parse(&text, &path)
        .map(Some)
        .map_err(|e| ImportError::source(&path, e.to_string()))
}

/// A grey map's red channel, as data.
fn grey(image: &Option<SourceImage>) -> Option<(&SourceImage, usize, bool)> {
    image.as_ref().map(|i| (i, 0, false))
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_image(path: &Path) -> Result<SourceImage, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    SourceImage::decode(path, &bytes).map_err(|e| ImportError::source(path, e.to_string()))
}

/// One channel of a texel as its file stores it, 0 to 1: colour sRGB-encoded (a
/// floating-point file's linear light encoded on the way), anything else as it is.
fn stored(image: &SourceImage, x: u32, y: u32, channel: usize, colour: bool) -> f64 {
    let at = (y * image.width + x) as usize * 4 + channel;
    match &image.texels {
        SourceTexels::Rgba8(t) => f64::from(t[at]) / 255.0,
        SourceTexels::Rgba16(t) => f64::from(t[at]) / 65535.0,
        SourceTexels::Rgba32F(t) => {
            let value = f64::from(t[at]);
            match colour && channel < 3 {
                true => {
                    let v = value.clamp(0.0, 1.0);
                    if v <= 0.0031308 {
                        v * 12.92
                    } else {
                        1.055 * v.powf(1.0 / 2.4) - 0.055
                    }
                }
                false => value.clamp(0.0, 1.0),
            }
        }
    }
}

/// A PNG whose channels come from other images — `(image, its channel, whether that is
/// colour)` — or are `fill` where there is none. It is the size of the largest source, a
/// smaller one sampled at the nearest texel, and 16 bits a channel when any source has more
/// than eight.
fn pack(channels: &[Option<(&SourceImage, usize, bool)>; 4], fill: [f64; 4]) -> Vec<u8> {
    let sources = channels.iter().flatten();
    let width = sources.clone().map(|(i, _, _)| i.width).max().unwrap_or(1);
    let height = sources.clone().map(|(i, _, _)| i.height).max().unwrap_or(1);
    let wide = sources.clone().any(|(i, _, _)| i.is_high_precision());
    let mut values = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            for (channel, source) in channels.iter().enumerate() {
                values.push(match source {
                    Some((image, from, colour)) => {
                        let sx = (u64::from(x) * u64::from(image.width) / u64::from(width)) as u32;
                        let sy =
                            (u64::from(y) * u64::from(image.height) / u64::from(height)) as u32;
                        stored(image, sx, sy, *from, *colour)
                    }
                    None => fill[channel],
                });
            }
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    let image = match wide {
        true => image::DynamicImage::ImageRgba16(
            image::ImageBuffer::from_raw(
                width,
                height,
                values
                    .iter()
                    .map(|v| (v * 65535.0).round() as u16)
                    .collect(),
            )
            .expect("sized above"),
        ),
        false => image::DynamicImage::ImageRgba8(
            image::ImageBuffer::from_raw(
                width,
                height,
                values.iter().map(|v| (v * 255.0).round() as u8).collect(),
            )
            .expect("sized above"),
        ),
    };
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("writing a PNG into memory cannot fail");
    png.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str) -> Option<(MapKind, String, Option<u32>)> {
        classify(Path::new(name)).map(|m| (m.kind, m.set, m.resolution))
    }

    #[test]
    fn names_from_every_library_are_read() {
        use MapKind::*;
        for (file, expected, set, resolution) in [
            (
                "brick_wall_001_diff_4k.jpg",
                BaseColor,
                "brick_wall_001",
                Some(4),
            ),
            (
                "brick_wall_001_nor_gl_4k.exr",
                Normal,
                "brick_wall_001",
                Some(4),
            ),
            (
                "brick_wall_001_nor_dx_2k.png",
                NormalDirectX,
                "brick_wall_001",
                Some(2),
            ),
            (
                "brick_wall_001_arm_1k.png",
                OcclusionRoughnessMetallic,
                "brick_wall_001",
                Some(1),
            ),
            (
                "brick_wall_001_disp_4k.png",
                Height,
                "brick_wall_001",
                Some(4),
            ),
            (
                "Bricks059_2K-JPG_Color.jpg",
                BaseColor,
                "Bricks059",
                Some(2),
            ),
            (
                "Bricks059_2K-PNG_NormalGL.png",
                Normal,
                "Bricks059",
                Some(2),
            ),
            (
                "Bricks059_2K-PNG_NormalDX.png",
                NormalDirectX,
                "Bricks059",
                Some(2),
            ),
            (
                "Bricks059_2K-JPG_AmbientOcclusion.jpg",
                Occlusion,
                "Bricks059",
                Some(2),
            ),
            (
                "Bricks059_2K-JPG_Metalness.jpg",
                Metallic,
                "Bricks059",
                Some(2),
            ),
            (
                "Bricks059_2K-JPG_Opacity.jpg",
                Opacity,
                "Bricks059",
                Some(2),
            ),
            ("Crate_BaseColor.png", BaseColor, "Crate", None),
            (
                "Crate_OcclusionRoughnessMetallic.png",
                OcclusionRoughnessMetallic,
                "Crate",
                None,
            ),
            ("Crate_Emissive.tga", Emissive, "Crate", None),
            ("Crate_Mixed_AO.png", Occlusion, "Crate", None),
            ("rock-albedo.tif", BaseColor, "rock", None),
            ("rock roughness.webp", Roughness, "rock", None),
            ("4k_tiles_height.png", Height, "4k_tiles", None),
        ] {
            assert_eq!(
                kind(file),
                Some((expected, set.to_owned(), resolution)),
                "{file}"
            );
        }
        assert_eq!(kind("preview.png"), None);
        assert_eq!(kind("brick_wall_001_diff_4k.blend"), None);
    }

    #[test]
    fn the_largest_resolution_and_the_opengl_normal_are_chosen() {
        let files: Vec<PathBuf> = [
            "wall_diff_2k.png",
            "wall_diff_4k.png",
            "wall_nor_dx_4k.png",
            "wall_nor_gl_4k.png",
            "wall_rough_4k.jpg",
            "wall_rough_4k.png",
            "other_diff_1k.png",
            "readme.txt",
        ]
        .map(PathBuf::from)
        .to_vec();
        let sets = detect(&files, &DetectOptions::default());
        assert_eq!(sets.len(), 2);
        let wall = &sets[1];
        assert_eq!(wall.name, "wall");
        assert_eq!(
            (wall.resolution, wall.resolutions.clone()),
            (Some(4), vec![2, 4])
        );
        assert_eq!(
            wall.maps[&MapKind::BaseColor],
            Path::new("wall_diff_4k.png")
        );
        assert_eq!(wall.maps[&MapKind::Normal], Path::new("wall_nor_gl_4k.png"));
        assert_eq!(
            wall.maps[&MapKind::Roughness],
            Path::new("wall_rough_4k.png")
        );
        assert!(!wall.maps.contains_key(&MapKind::NormalDirectX));
        assert_eq!(wall.unused.len(), 3);

        let small = detect(
            &files,
            &DetectOptions {
                resolution: Some(2),
                ..Default::default()
            },
        );
        assert_eq!(
            small[1].maps[&MapKind::BaseColor],
            Path::new("wall_diff_2k.png")
        );
        assert_eq!(small[1].resolution, Some(2));

        let unreal = detect(
            &[PathBuf::from("Crate_Normal.png")],
            &DetectOptions {
                normal_is_directx: true,
                ..Default::default()
            },
        );
        assert!(unreal[0].maps.contains_key(&MapKind::NormalDirectX));
    }
}

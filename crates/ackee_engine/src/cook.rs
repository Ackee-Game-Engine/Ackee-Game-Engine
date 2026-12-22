//! Cooking: a game's asset directory becomes one `.ackpak` content pack.
//!
//! - glTF models are imported and stored as cooked models (no glTF parsing, base64 or PNG
//!   decoding at load time), with the images their materials use as cooked textures.
//! - The startup scene, its prefabs, the character files (`*.character.ron`), the material
//!   files (`*.material.ron`) and the input map are parsed, and the models, materials and
//!   textures they use must be in the asset directory, so broken files fail the cook instead
//!   of the shipped game.
//! - Character meshes (the ones with morph targets or eight influences) are snapped onto the
//!   grids the cooked format stores in sixteen bits, which is most of what makes a character
//!   small; every other mesh is stored bit for bit as it always was.
//! - Textures the scene's and prefabs' materials use become cooked textures (a mip chain in
//!   BC7, BC5, BC6H or RGBA8; see [`ackee_asset::CookedTexture`]) under the same name, from
//!   any of [`ackee_asset::TEXTURE_EXTENSIONS`]. A texture's settings file
//!   (`<texture>.texture.ron`) is applied — its Full size limit, colour space, compression,
//!   mip filter, channel order and normal flip — and stored beside it for the Downlevel size
//!   limit, which is applied at load. Other textures are decoded once to check them and
//!   stored as they are; sounds, fonts and other data files are copied.
//! - Equirectangular sky images (`.hdr`) become cooked environments: the skybox cube map, the
//!   prefiltered specular mips and the irradiance, so a packaged game doesn't filter them at
//!   load time (see [`ackee_asset::environment`]).
//! - Baked light probe volumes (`.probes`, from `ackee bake`) are checked and stored; the
//!   scene's volumes must have been baked. A volume with `light_probes.times` is asked for its
//!   keyframe files (`<file>.06.00.probes`) rather than for `file`, which a keyframed bake
//!   never writes.
//! - Physics material files (`*.physmat.ron`) are parsed. Models that `ConvexHull` colliders
//!   use get their hull computed once and stored next to them as `<model>.hull`.
//! - Terrain manifests (`*.terrain.ron`) are loaded with every tile, which checks each tile
//!   against the content hash the manifest records (the same hash its pack entry gets) and that
//!   neighbouring tiles share their edges. Tiles (`.tile`) are checked and stored. The
//!   foliage files the manifest names must exist.
//! - Foliage layers (`*.foliage.ron`) are parsed, and the meshes they name must exist.
//! - Water bodies (`*.water.ron`) are parsed with the flow painted over them.
//! - Every terrain the startup scene places gets its **sky-exposure map** baked (`<terrain>.expo`,
//!   `ACKEXPO`): sky visibility and a puddle mask per metre of ground, traced with
//!   `ackee_bake`'s BVH against the scene's static meshes and the terrain itself. The map goes
//!   into the pack *and* is written beside the manifest, so a loose run and a packaged run
//!   read the same bytes and their reports compare. The bake is cached under
//!   [`CookOptions::cache`] by what it depends on, like the virtual geometry DAG.
//! - A character's side-cars go in with it: grooms of strand hair (`*.ackhair`) are copied as
//!   they are once their header and length have been checked, and the `*.shapes.ron`,
//!   `*.lods.ron` and `*.cloth.ron` files are parsed. A `*.creator.ron` recipe is **not**
//!   packed -- it is what a character was made from rather than part of one, so it stays on
//!   disk beside the saves.
//! - The character's animation files are parsed so that a broken one fails the cook rather
//!   than the shipped game: animation graphs (`*.animgraph.ron`) are compiled against the
//!   animation node table, and rigs (`*.rig.ron`), retarget profiles (`*.retarget.ron`),
//!   facial performances (`*.facecap.ron`) and face maps (`*.facemap.ron`) are parsed. Unlike
//!   the `*.graph.ron` modules -- which are code, and ship beside the pack so they can be
//!   reloaded -- an animation graph is an asset of the character, so it goes **inside** the
//!   pack with everything else the character names.
//! - Character meshes are quantized and animation keys reduced as `[cook]` says
//!   ([`CookOptions::quantize_meshes`] and [`CookOptions::compress_animations`]).
//! - Sprite atlases (`*.atlas.ron`, Phase 58d) are packed: the images of a folder, or the
//!   images a scene's sprites, tilemaps and 2D skeletons draw, go onto pages
//!   (`<atlas>.<n>.png`) with padding and extruded edges, and [`ackee_2d::atlas::INDEX_NAME`]
//!   says where each went. The packed images themselves are left out of the pack (unless a
//!   material samples one), and the engine draws a sprite that names one from its page.
//! - `saves/`, hidden files, `*.creator.ron` recipes, the files models were imported from
//!   (the `import.source` a `<model>.model.ron` names) and unknown file types are left out.
//!
//! A packaged player mounts the pack with [`ackee_vfs::mount`] at the directory the scene
//! paths are relative to, and every load reads from it.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ackee_asset::{CookedTexture, StreamedTexture, TextureData, TextureUsage};
use ackee_scene::character::CharacterAsset;
use ackee_scene::format::{
    EntityDesc, MaterialDesc, MeshDesc, ModelSettings, PhysicsMaterialDesc, SceneFile, ShapeDesc,
};
use ackee_scene::texture_settings::{TEXTURE_SETTINGS_SUFFIX, TextureSettings};
use ackee_vfs::{PackFile, PackSink, PackWriter};

/// What to cook.
#[derive(Debug, Clone)]
pub struct CookOptions {
    /// The asset directory; pack names are relative to it.
    pub root: PathBuf,
    /// The startup scene, validated with its prefabs.
    pub scene: Option<PathBuf>,
    /// The input map, validated.
    pub input: Option<PathBuf>,
    /// Block-compress material textures (BC7, BC5 and BC6H). Off stores their mip chains as
    /// RGBA8 (half floats for a high dynamic range source), which renders exactly like the
    /// loose files.
    pub compress_textures: bool,
    /// Snap character meshes onto the sixteen-bit grids the cooked format stores, which is
    /// most of what makes a character small. On by default: it touches only the meshes with
    /// morph targets or more than four influences, and leaves every other mesh bit for bit as
    /// it was.
    pub quantize_meshes: bool,
    /// Drop the animation keys a clip can be rebuilt from within a tolerance nobody can see.
    ///
    /// **Off** by default, and it has to be: `ackee parity` compares a packaged run against a
    /// loose-file run byte for byte, and a clip with fewer keys samples to a slightly
    /// different pose, so turning this on for every sample would break that comparison for all
    /// of them. A project that wants the megabytes asks for them.
    pub compress_animations: bool,
    /// Where to keep built virtual geometry between cooks, keyed by the content hash of the
    /// model it came from. `None` builds every DAG every time.
    ///
    /// Building the DAG for a statue of two million triangles is the slowest thing the cook
    /// does by a wide margin — minutes, against the seconds a glTF import and a texture
    /// compression take — and a gallery of them would make every cook of a one-line scene
    /// change unbearable. The cache is keyed by what the build depends on and nothing else, so
    /// a hit is exactly the bytes a build would have produced.
    pub cache: Option<PathBuf>,
    /// Split material textures for streaming (Phase 28i, ADR 0068): a texture at least
    /// [`CookOptions::stream_min_size`] on its larger side keeps its levels of 128 texels and
    /// under inline and writes each level above them as a side entry of its own
    /// (`<texture>.m<level>`, or `<model>.i<image>.m<level>` for an image cooked into a
    /// model), which a renderer with a texture budget reads as its frames ask for them. On by
    /// default: a renderer without a budget reads every level as the texture loads, and draws
    /// exactly what it drew from the whole texture.
    pub stream_textures: bool,
    /// The smallest texture that streams, on its larger side.
    pub stream_min_size: u32,
    /// Where the texture work runs (Phase 57): `auto` takes the GPU only where it gives the
    /// CPU's bytes, so a default cook's hashes are the same on every machine.
    pub tool_device: ackee_gpu_jobs::ToolDevice,
    /// Runs the GPU paths and the CPU's both, fails the cook where they differ past a task's
    /// tolerance, and packs the CPU's result.
    pub verify_gpu: bool,
    /// The incremental cook's derived-data cache (Phase 73d, ADR 0105): each file's pack
    /// entries kept under a key made of everything the cook reads for it -- its bytes, its
    /// settings, its dependencies' bytes, the cook's own build and, for GPU work, the device --
    /// so a file whose key is unchanged is not cooked again. `None` cooks every file.
    pub derived_data: Option<ackee_assetdb::DerivedDataCache>,
    /// The asset registry's index (Phase 73b): refreshed before the cook, and written after it
    /// with what each asset cooked to. `None` builds the registry in memory.
    pub registry_index: Option<PathBuf>,
    /// The `[assets]` rules (Phase 73e), checked before anything is cooked: broken ones are
    /// warnings, or errors with `validation_errors`.
    pub validation: ackee_project::AssetsSection,
    /// `[audio.cook]` (Phase 83b): WAV and FLAC sources encoded to Ogg Vorbis at this quality,
    /// their loudness measured and written into the file and the report. `None` (the default)
    /// packs sounds as authored.
    pub audio_encode: Option<ackee_audio::encode::EncodeSettings>,
    /// `[cook] small_textures` (Phase 75a): material textures left to `Auto` are cooked as
    /// `Small` -- BC4, BC1 or what `Auto` gives -- instead. Off by default.
    pub small_textures: bool,
    /// Compressed textures in ASTC, for phones and tablets, rather than the desktop's BC
    /// (Phase 100A11): `ackee package --target ios` sets it. Only with `compress_textures`.
    pub textures_for_phones: bool,
}

impl CookOptions {
    /// What material textures compress to.
    pub fn texture_target(&self) -> ackee_asset::TextureTarget {
        match (self.compress_textures, self.textures_for_phones) {
            (false, _) => ackee_asset::TextureTarget::Uncompressed,
            (true, false) => ackee_asset::TextureTarget::Bc,
            (true, true) => ackee_asset::TextureTarget::Astc,
        }
    }
}

impl Default for CookOptions {
    /// The project defaults, with no asset directory: the settings `ackee.toml`'s `[cook]`
    /// section starts from.
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            scene: None,
            input: None,
            compress_textures: true,
            textures_for_phones: false,
            quantize_meshes: true,
            compress_animations: false,
            cache: None,
            stream_textures: true,
            stream_min_size: ackee_asset::DEFAULT_STREAM_MIN_SIZE,
            tool_device: ackee_gpu_jobs::ToolDevice::Auto,
            verify_gpu: false,
            derived_data: None,
            registry_index: None,
            validation: ackee_project::AssetsSection::default(),
            audio_encode: None,
            small_textures: false,
        }
    }
}

/// Bumped whenever what the cook writes for the same inputs changes in a way the build's own
/// identity would not show -- which, since `tool_version` hashes the running executable, is
/// only a change of the cache's own entry format. Anything a cook step reads must be a
/// dependency the registry finds (a quoted path, a side-car) or go into `CookContext::key`.
pub const COOK_CACHE_VERSION: u32 = 1;

/// The cook's identity for the cache: SHA-256 of the running executable, so any rebuild of the
/// engine misses every entry and no entry made by other code is ever read. Machines running the
/// same build share entries through a shared cache directory.
///
/// Hashing an 80 MB executable is most of what a cook that changed nothing costs, so the hash is
/// remembered in the cache directory under the executable's path, size and modification time,
/// and read back while those are unchanged.
fn tool_version(cache: Option<&Path>) -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        let Some(exe) = std::env::current_exe().ok() else {
            return format!("ackee {}", env!("CARGO_PKG_VERSION"));
        };
        let stamp = std::fs::metadata(&exe).ok().map(|m| {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}|{}|{modified}", exe.display(), m.len())
        });
        let remembered = cache.map(|cache| cache.join("tool-version.txt"));
        if let (Some(file), Some(stamp)) = (&remembered, &stamp)
            && let Ok(text) = std::fs::read_to_string(file)
            && let Some((at, hash)) = text.trim().rsplit_once('\n')
            && at == stamp
            && hash.len() == 64
        {
            return hash.to_owned();
        }
        match std::fs::read(&exe) {
            Ok(bytes) => {
                let hash = ackee_assetdb::content_hash(&bytes);
                if let (Some(file), Some(stamp)) = (&remembered, &stamp) {
                    let _ = ackee_assetdb::registry::write_atomically(
                        file,
                        format!("{stamp}\n{hash}\n").as_bytes(),
                    );
                }
                hash
            }
            Err(_) => format!("ackee {}", env!("CARGO_PKG_VERSION")),
        }
    })
}

/// The device the GPU tool jobs run on, as the cache keys it: the CPU for `auto` and `cpu`,
/// whose GPU paths give the CPU's bytes (Phase 57), and the adapter for `gpu`.
fn device_key(device: ackee_gpu_jobs::ToolDevice) -> String {
    match device {
        ackee_gpu_jobs::ToolDevice::Auto | ackee_gpu_jobs::ToolDevice::Cpu => "cpu".into(),
        ackee_gpu_jobs::ToolDevice::Gpu => match ackee_gpu_jobs::GpuJobs::shared() {
            Ok(jobs) => format!(
                "gpu:{}",
                jobs.lock().map(|j| j.adapter_name()).unwrap_or_default()
            ),
            Err(_) => "gpu:none".into(),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CookKind {
    /// A locale's strings (`strings/<locale>.ron`, Phase 59d), checked and stored as they are.
    Strings,
    /// A tile set (`*.tileset.ron`, Phase 58a), checked and stored as it is.
    TileSet,
    /// A sprite atlas (`*.atlas.ron`, Phase 58d), and the index of where its sprites went.
    SpriteAtlas,
    /// One page of a sprite atlas (`<atlas>.<n>.png`), packed by the cook.
    AtlasPage,
    /// A fracture asset (`*.fracture.ron`, Phase 62a), stored with the geometry collection its
    /// mesh breaks into (`<asset>.collection`).
    Fracture,
    /// A vertex animation texture's source (`*.vat.ron`, Phase 63b), stored with the textures
    /// it bakes (`<asset>.vat`).
    Vat,
    /// A lens flare (`*.flare.ron`, Phase 63a), checked and stored as it is.
    Flare,
    /// A post effect (`*.post.ron`, Phase 63c), its shader checked against the interface.
    PostEffect,
    /// A synth graph (`*.synth.ron`, Phase 64), built to check it, its samples decoded.
    Synth,
    Model,
    ConvexHull,
    VirtualGeometry,
    VirtualProxy,
    VirtualGeometryPage,
    ModelSettings,
    Texture,
    /// A texture's settings file (`<texture>.texture.ron`), checked and stored beside it.
    TextureSettings,
    /// One streamed level of a texture (`<texture>.m<level>`, Phase 28i), written beside the
    /// texture or the model whose image it is.
    TextureLevel,
    Environment,
    LightProbes,
    Sound,
    Scene,
    Prefab,
    Material,
    PhysicsMaterial,
    Character,
    Ragdoll,
    AnimationGraph,
    Rig,
    Retarget,
    FaceCapture,
    FaceMap,
    /// A groom of strand hair (`*.ackhair`), copied into the pack as it is.
    Groom,
    /// One of a character's other side-cars: `*.shapes.ron`, `*.lods.ron` or `*.cloth.ron`.
    /// They are one kind because they are one thing -- what a glTF has no place for -- and a
    /// cook report that counted them apart would say nothing a character's own file does not.
    CharacterSidecar,
    Foliage,
    Terrain,
    TerrainTile,
    /// A terrain's baked sky-exposure and puddle map (`<terrain>.expo`), built by the cook
    /// rather than found on disk.
    SkyExposure,
    /// A scene's baked navigation (`<scene>.nav`), built by the cook rather than found on
    /// disk.
    Navigation,
    /// A model's opacity micromaps (`<model>.omm`, Phase 28h): its masked primitives' alpha,
    /// baked for the ray scene by the cook.
    OpacityMicromap,
    Lut,
    InputMap,
    Font,
    /// A project's gameplay tags (`tags.ron`, Phase 54a).
    Tags,
    /// An effect (`*.effect.ron`, Phase 54b).
    Effect,
    /// A data table (`*.table.ron`, Phase 54c), checked cell by cell.
    DataTable,
    Data,
}

impl CookKind {
    /// Every kind, in declaration order: how the derived-data cache writes a kind and reads it
    /// back.
    pub const ALL: [Self; 47] = [
        Self::Strings,
        Self::TileSet,
        Self::SpriteAtlas,
        Self::AtlasPage,
        Self::Fracture,
        Self::Vat,
        Self::Flare,
        Self::PostEffect,
        Self::Synth,
        Self::Model,
        Self::ConvexHull,
        Self::VirtualGeometry,
        Self::VirtualProxy,
        Self::VirtualGeometryPage,
        Self::ModelSettings,
        Self::Texture,
        Self::TextureSettings,
        Self::TextureLevel,
        Self::Environment,
        Self::LightProbes,
        Self::Sound,
        Self::Scene,
        Self::Prefab,
        Self::Material,
        Self::PhysicsMaterial,
        Self::Character,
        Self::Ragdoll,
        Self::AnimationGraph,
        Self::Rig,
        Self::Retarget,
        Self::FaceCapture,
        Self::FaceMap,
        Self::Groom,
        Self::CharacterSidecar,
        Self::Foliage,
        Self::Terrain,
        Self::TerrainTile,
        Self::SkyExposure,
        Self::Navigation,
        Self::OpacityMicromap,
        Self::Lut,
        Self::InputMap,
        Self::Font,
        Self::Tags,
        Self::Effect,
        Self::DataTable,
        Self::Data,
    ];

    /// Whether entries of this kind are uploaded to the GPU when they load, which is what the
    /// registry counts as an asset's video memory.
    pub fn in_video_memory(self) -> bool {
        matches!(
            self,
            Self::Model
                | Self::VirtualGeometry
                | Self::VirtualProxy
                | Self::VirtualGeometryPage
                | Self::Texture
                | Self::TextureLevel
                | Self::Environment
                | Self::LightProbes
                | Self::TerrainTile
                | Self::SkyExposure
                | Self::OpacityMicromap
                | Self::Lut
                | Self::AtlasPage
                | Self::Vat
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Strings => "strings",
            Self::TileSet => "tile set",
            Self::SpriteAtlas => "sprite atlas",
            Self::AtlasPage => "atlas page",
            Self::Fracture => "fracture",
            Self::Vat => "vertex animation",
            Self::Flare => "lens flare",
            Self::PostEffect => "post effect",
            Self::Synth => "synth",
            Self::Model => "model",
            Self::ConvexHull => "convex hull",
            Self::VirtualGeometry => "virtual geometry",
            Self::VirtualProxy => "virtual geometry proxy",
            Self::VirtualGeometryPage => "virtual geometry page",
            Self::ModelSettings => "model settings",
            Self::Texture => "texture",
            Self::TextureSettings => "texture settings",
            Self::TextureLevel => "texture level",
            Self::Environment => "environment",
            Self::Lut => "colour lookup table",
            Self::LightProbes => "light probes",
            Self::Sound => "sound",
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Material => "material",
            Self::PhysicsMaterial => "physics material",
            Self::Character => "character",
            Self::Ragdoll => "ragdoll",
            Self::AnimationGraph => "animation graph",
            Self::Rig => "rig",
            Self::Retarget => "retarget profile",
            Self::FaceCapture => "facial performance",
            Self::FaceMap => "face map",
            Self::Groom => "groom",
            Self::CharacterSidecar => "character side-car",
            Self::Foliage => "foliage",
            Self::Terrain => "terrain",
            Self::TerrainTile => "terrain tile",
            Self::SkyExposure => "sky exposure",
            Self::Navigation => "navigation",
            Self::OpacityMicromap => "opacity micromap",
            Self::InputMap => "input map",
            Self::Font => "font",
            Self::Tags => "gameplay tags",
            Self::Effect => "effect",
            Self::DataTable => "data table",
            Self::Data => "data",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookedFile {
    /// Pack name, `/`-separated.
    pub name: String,
    pub kind: CookKind,
    pub source_size: u64,
    pub cooked_size: u64,
    /// Models: the meshlets the GPU-driven path will cull this model in, over every primitive,
    /// and their triangles. Zero for a skinned model, which stays on the vertex path, and for
    /// everything that is not a model.
    pub meshlets: u32,
    pub meshlet_triangles: u32,
    /// Virtual geometry: the clusters of its DAG and how deep the DAG is. Zero for everything
    /// else. The two together are what a virtual model costs: clusters are descriptors that
    /// stay resident, and the depth is how many dispatches a traversal takes.
    pub clusters: u32,
    pub dag_levels: u32,
}

#[derive(Debug, Default)]
pub struct CookReport {
    pub files: Vec<CookedFile>,
    /// Files left out, relative to the root, with the reason.
    pub skipped: Vec<(String, &'static str)>,
    /// What the cook found worth saying that doesn't stop it: keys a locale's strings lack
    /// (Phase 59d), and the `[assets]` rules an asset breaks (Phase 73e).
    pub warnings: Vec<String>,
    /// How the derived-data cache did (Phase 73d): sources whose entries came from it, and
    /// sources cooked. All zero without a cache.
    pub cache: ackee_assetdb::CacheCounts,
    /// The sources that came from the cache, by pack name.
    pub cached: Vec<String>,
    /// Everything the reference checks and the `[assets]` rules found (Phase 73a, 73e).
    pub problems: Vec<ackee_assetdb::Problem>,
    /// Each sound the cook encoded, with what it measured (Phase 83b), in pack order.
    pub loudness: Vec<SoundLoudness>,
}

/// A cooked sound's loudness (Phase 83b), read back from its comment header, so a sound that
/// came from the derived-data cache is listed as one cooked now is.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundLoudness {
    pub name: String,
    /// Integrated loudness (EBU R128), LUFS; `None` for silence or under 400 ms.
    pub lufs: Option<f64>,
    /// Sample peak, dBFS.
    pub peak_db: Option<f64>,
    /// The gain the cook gave it to reach `[audio.cook] target_lufs`, dB.
    pub gain_db: f64,
}

impl SoundLoudness {
    /// What a cooked sound's comment header says, or `None` for a sound the cook did not
    /// encode.
    pub fn read(name: &str, data: &[u8]) -> Option<Self> {
        if !data.starts_with(b"OggS") {
            return None;
        }
        let tag = |t: &str| ackee_audio::encode::vorbis_comment(data, t);
        let lufs = tag("ACKEE_LUFS")?;
        Some(Self {
            name: name.to_owned(),
            lufs: lufs.parse().ok(),
            peak_db: tag("ACKEE_PEAK_DB").and_then(|p| p.parse().ok()),
            gain_db: tag("ACKEE_GAIN_DB")
                .and_then(|g| g.parse().ok())
                .unwrap_or(0.0),
        })
    }
}

impl CookReport {
    pub fn source_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.source_size).sum()
    }

    pub fn count(&self, kind: CookKind) -> usize {
        self.files.iter().filter(|f| f.kind == kind).count()
    }

    /// Meshlets over every model cooked, and their triangles. What a pack costs the meshlet
    /// path, and the first place to look when a scene is drawing more clusters than it should.
    pub fn meshlets(&self) -> (u32, u32) {
        self.files.iter().fold((0, 0), |(meshlets, triangles), f| {
            (meshlets + f.meshlets, triangles + f.meshlet_triangles)
        })
    }

    /// Clusters over every virtual geometry asset cooked, and the deepest DAG among them.
    pub fn clusters(&self) -> (u32, u32) {
        self.files.iter().fold((0, 0), |(clusters, levels), f| {
            (clusters + f.clusters, levels.max(f.dag_levels))
        })
    }

    /// Pages the virtual geometry assets came to, which is what has to stream.
    pub fn geometry_pages(&self) -> usize {
        self.count(CookKind::VirtualGeometryPage)
    }
}

/// For each locale's strings, the keys the project's default locale has and it lacks.
fn untranslated(root: &Path) -> Vec<String> {
    let Ok(tables) = crate::strings::load_tables(root, &[]) else {
        return Vec::new();
    };
    let strings = ackee_scene::strings::Strings {
        default_locale: crate::strings::default_locale(&tables),
        tables,
        ..Default::default()
    };
    let mut out = Vec::new();
    for locale in strings
        .tables
        .keys()
        .filter(|l| **l != strings.default_locale)
    {
        let missing = strings.untranslated(locale);
        if !missing.is_empty() {
            out.push(format!(
                "strings/{locale}.ron lacks {} of {}'s keys: {}",
                missing.len(),
                strings.default_locale,
                missing.join(", ")
            ));
        }
    }
    out
}

/// Cooks every asset under `options.root` into a pack.
pub fn cook(options: &CookOptions) -> Result<(PackWriter, CookReport), String> {
    let mut pack = PackWriter::new();
    let report = cook_into(options, &mut pack)?;
    Ok((pack, report))
}

/// How many files the workers cook at once before their entries are written: enough to keep
/// every worker busy, few enough that what a batch holds -- a decoded 4096-pixel image is
/// 64 MiB, its cooked chain a third of that again -- is a few hundred megabytes, not the whole
/// project (ADR 0161).
fn cook_batch_size() -> usize {
    (ackee_core::tasks::thread_count() * 2).max(4)
}

/// [`cook`] into `pack`, which takes each file's entries as its batch is done.
fn cook_into(options: &CookOptions, pack: &mut dyn PackSink) -> Result<CookReport, String> {
    let root = &options.root;
    if !root.is_dir() {
        return Err(format!(
            "asset directory `{}` does not exist",
            root.display()
        ));
    }
    build_stacked_terrains(options)?;
    let mut files = Vec::new();
    let mut report = CookReport::default();
    collect(root, root, &mut files, &mut report.skipped)
        .map_err(|e| format!("cannot list `{}`: {e}", root.display()))?;
    files.sort();
    skip_import_sources(&mut files, &mut report.skipped);

    let scene_name = options
        .scene
        .as_deref()
        .map(|scene| pack_name(root, scene))
        .transpose()?;
    let input_name = options
        .input
        .as_deref()
        .map(|input| pack_name(root, input))
        .transpose()?;
    for required in [&scene_name, &input_name].into_iter().flatten() {
        if !files.iter().any(|(name, _)| name == required) {
            return Err(format!(
                "`{required}` is not in the asset directory `{}`",
                root.display()
            ));
        }
    }

    let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();

    // The registry (Phase 73b): every asset's id, dependencies and hash, from the index when
    // there is one. References that cannot be followed fail the cook here, naming the file and
    // the line (73a); the `[assets]` rules warn, or fail with `validation_errors` (73e).
    let mut registry = ackee_assetdb::Registry::open(root, options.registry_index.as_deref())?;
    report.problems = ackee_assetdb::validate::check_references(&registry);
    report.problems.extend(ackee_assetdb::validate::validate(
        &registry,
        &options.validation,
    ));
    let errors: Vec<String> = report
        .problems
        .iter()
        .filter(|p| p.error)
        .map(ackee_assetdb::Problem::to_text)
        .collect();
    if !errors.is_empty() {
        return Err(format!(
            "{} {} the cook:\n  {}",
            errors.len(),
            if errors.len() == 1 {
                "asset problem stops"
            } else {
                "asset problems stop"
            },
            errors.join("\n  ")
        ));
    }
    report.warnings.extend(
        report
            .problems
            .iter()
            .filter(|p| !p.error)
            .map(ackee_assetdb::Problem::to_text),
    );

    let entities = referenced_entities(options, &names);
    let usages = texture_usages(&entities, &names, root);
    let atlases = sprite_atlases(root, &names, &entities)?;
    // UDIM sets materials name (Phase 75d): cooked below as one atlas each, so their tiles are
    // not cooked on their own.
    let udims: Vec<(String, TextureUsage)> = {
        let mut sets: Vec<_> = usages
            .iter()
            .filter(|(name, _)| ackee_asset::udim::is_udim(name))
            .map(|(name, usage)| (name.clone(), *usage))
            .collect();
        sets.sort_by(|a, b| a.0.cmp(&b.0));
        sets
    };
    let udim_tiles: HashSet<String> = udims
        .iter()
        .flat_map(|(pattern, _)| {
            (ackee_asset::udim::FIRST_TILE..=ackee_asset::udim::LAST_TILE).map(move |tile| {
                ackee_asset::udim::tile_path(Path::new(pattern), tile)
                    .to_string_lossy()
                    .into_owned()
            })
        })
        .collect();
    files.retain(|(name, _)| !udim_tiles.contains(name));
    // An image only models name is cooked into each model that names it, which is all a
    // packaged game reads of it (ADR 0161): the file itself would be the source again, stored
    // as it is beside the cooked copies.
    let model_only = model_only_images(root, &files, &usages, &atlases, &entities);
    files.retain(|(name, _)| {
        let skipped = model_only.contains(name);
        if skipped {
            report
                .skipped
                .push((name.clone(), "cooked into the models that name it"));
        }
        !skipped
    });
    // A packed image is drawn from its page; one a material samples is cooked as well.
    files.retain(|(name, _)| {
        let sampled = usages.get(name).is_some_and(|usage| usage.is_material());
        let packed = atlases.index.sprites.contains_key(name) && !sampled;
        if packed {
            report
                .skipped
                .push((name.clone(), "packed into a sprite atlas"));
        }
        !packed
    });
    let hulls = hull_models(&entities, root);
    let geometry = virtual_models(&entities, &names, root)?;
    let exposure = sky_exposure_maps(options, &names)?;
    let navigation = navigation_maps(options, &names)?;
    let partitions = far_field_partitions(options, &names)?;
    let context = CookContext {
        options,
        root,
        names: &names,
        usages: &usages,
        hulls: &hulls,
        geometry: &geometry,
        exposure: &exposure,
        navigation: &navigation,
        partitions: &partitions,
        atlases: &atlases,
        scene_name: &scene_name,
        input_name: &input_name,
        registry: &registry,
        model_images: ModelImages::default(),
        derived_data: options.derived_data.as_ref(),
        settings: options
            .derived_data
            .as_ref()
            .map(|_| settings_key(options))
            .unwrap_or_default(),
        device: options
            .derived_data
            .as_ref()
            .map(|_| device_key(options.tool_device))
            .unwrap_or_default(),
    };

    // Files are cooked on the worker pool — decoding a glTF and block-compressing its textures
    // is the slowest thing the engine does outside a frame — and their results are written into
    // the pack in the order `files` gives, not the order the workers finished. The pack is
    // therefore byte-identical however many threads cooked it. With a derived-data cache, a
    // file whose key is there is read back instead: exactly the entries a cook would write.
    let mut measured: Vec<(String, u64, u64)> = Vec::new();
    // Images are cooked a stretch of batches ahead, on threads of their own: compressing them is
    // the GPU's work and most of a cook's, and the workers cook and write what came before
    // meanwhile.
    let mut batches: Vec<Vec<(String, PathBuf)>> = Vec::new();
    // A pack entry is its name and 36 bytes; a model has one of its own and one for each of its
    // images' larger levels, a dozen or so.
    pack.expect_index(
        files
            .iter()
            .map(|(name, _)| (name.len() as u64 + 44) * 16)
            .sum(),
    );
    let mut files = files.into_iter().peekable();
    while files.peek().is_some() {
        batches.push(files.by_ref().take(cook_batch_size()).collect());
    }
    let mut batches = batches.into_iter();
    let mut next_stretch =
        move || -> Vec<Vec<(String, PathBuf)>> { batches.by_ref().take(IMAGES_AHEAD).collect() };
    let mut stretch = next_stretch();
    let mut index = 0;
    context.model_images.prepare(&context, &stretch, index);
    while !stretch.is_empty() {
        let coming = next_stretch();
        index += 1;
        std::thread::scope(|scope| -> Result<(), String> {
            if !coming.is_empty() {
                let (context, coming) = (&context, &coming);
                scope.spawn(move || context.model_images.prepare(context, coming, index));
            }
            for batch in std::mem::take(&mut stretch) {
                let cooked = ackee_core::tasks::par_map(batch, |(name, path)| {
                    let key = context.key(&name);
                    if let Some(key) = &key
                        && let Some((entries, shared)) = context.cached(key)
                    {
                        return Ok((name, entries, Some(shared)));
                    }
                    let entries =
                        cook_one(&context, &name, &path).map_err(|e| (name.clone(), e))?;
                    if let (Some(key), Some(cache)) = (&key, context.derived_data) {
                        cache.put(key, &encode_entries(&entries, Some(cache)));
                    }
                    Ok((name, entries, None))
                });
                let mut packed = Vec::new();
                for result in cooked {
                    let (source, entries, cached) = result.map_err(|(_, e): (String, String)| e)?;
                    if context.derived_data.is_some() {
                        match cached {
                            Some(shared) => {
                                report.cache.hits += 1;
                                report.cache.shared_hits += usize::from(shared);
                                report.cached.push(source.clone());
                            }
                            None => report.cache.misses += 1,
                        }
                    }
                    let bytes = entries.iter().map(|e| e.data.len() as u64).sum();
                    let video = entries
                        .iter()
                        .map(|e| video_memory_of(&registry, &source, e))
                        .sum();
                    measured.push((source, bytes, video));
                    for entry in entries {
                        if entry.kind == CookKind::Sound
                            && let Some(loudness) = SoundLoudness::read(&entry.name, &entry.data)
                        {
                            report.loudness.push(loudness);
                        }
                        report.files.push(CookedFile {
                            name: entry.name.clone(),
                            kind: entry.kind,
                            source_size: entry.source_size,
                            cooked_size: entry.data.len() as u64,
                            meshlets: entry.meshlets.0,
                            meshlet_triangles: entry.meshlets.1,
                            clusters: entry.clusters.0,
                            dag_levels: entry.clusters.1,
                        });
                        packed.push(PackFile {
                            name: entry.name,
                            data: entry.data,
                            compress: entry.compress,
                        });
                    }
                }
                pack.add_all(packed)
                    .map_err(|e| format!("cannot write to the pack: {e}"))?;
            }
            Ok(())
        })?;
        stretch = coming;
    }
    if !atlases.index.sprites.is_empty() {
        let data = atlases.index.to_ron().into_bytes();
        report.files.push(CookedFile {
            name: ackee_2d::atlas::INDEX_NAME.to_owned(),
            kind: CookKind::SpriteAtlas,
            source_size: 0,
            cooked_size: data.len() as u64,
            meshlets: 0,
            meshlet_triangles: 0,
            clusters: 0,
            dag_levels: 0,
        });
        pack.add(ackee_2d::atlas::INDEX_NAME, data, true)
            .map_err(|e| format!("cannot add `{}`: {e}", ackee_2d::atlas::INDEX_NAME))?;
    }
    for (pattern, usage) in &udims {
        for entry in cook_udim(options, root, pattern, *usage)? {
            report.files.push(CookedFile {
                name: entry.name.clone(),
                kind: entry.kind,
                source_size: entry.source_size,
                cooked_size: entry.data.len() as u64,
                meshlets: 0,
                meshlet_triangles: 0,
                clusters: 0,
                dag_levels: 0,
            });
            pack.add(&entry.name, entry.data, entry.compress)
                .map_err(|e| format!("cannot add `{}`: {e}", entry.name))?;
        }
    }
    report.warnings.extend(untranslated(root));
    // What each asset cooked to, for the size map (73c), kept in the index for the editor.
    for (source, bytes, video) in measured {
        registry.record_cook(&source, bytes, video);
    }
    if let Some(index) = &options.registry_index {
        // An index that cannot be written costs the next cook a full scan, nothing more.
        if let Err(error) = registry.save(index) {
            report
                .warnings
                .push(format!("the asset registry was not saved: {error}"));
        }
    }
    Ok(report)
}

/// The images in `files` that models keep in files of their own and that nothing else uses:
/// no material, sprite, particle system, sprite atlas or scene names them. A file another kind
/// of asset names (a UI image a scene draws, say) is kept, and so is any image whose glTF
/// cannot be read here, which its own cook then reports.
fn model_only_images(
    root: &Path,
    files: &[(String, PathBuf)],
    usages: &HashMap<String, TextureUsage>,
    atlases: &SpriteAtlases,
    entities: &[EntityDesc],
) -> HashSet<String> {
    let models: Vec<&PathBuf> = files
        .iter()
        .filter(|(name, _)| name.ends_with(".gltf") || name.ends_with(".glb"))
        .map(|(_, path)| path)
        .collect();
    let named: Vec<Option<HashSet<String>>> = ackee_core::tasks::par_map(models, |path| {
        let images = ackee_asset::gltf_image_files(path).ok()?;
        Some(
            images
                .into_iter()
                .filter_map(|(file, _)| pack_name(root, &file?).ok())
                .collect(),
        )
    });
    let mut only: HashSet<String> = named.into_iter().flatten().flatten().collect();
    // What other assets name, by the references the cook follows for them.
    for entity in entities {
        entity.visit(&mut |e| {
            for reference in asset_references(e) {
                if let Ok(name) = pack_name(root, Path::new(reference.as_ref())) {
                    only.remove(&name);
                }
            }
        });
    }
    only.retain(|name| {
        !usages.contains_key(name)
            && !atlases.index.sprites.contains_key(name)
            && files.iter().any(|(file, _)| file == name)
    });
    only
}

/// Whether the model `name`'s settings file asks for smaller vertices (Phase 75e).
fn compact_vertices(root: &Path, name: &str) -> Result<bool, String> {
    let path = root.join(format!(
        "{name}{}",
        ackee_scene::format::MODEL_SETTINGS_SUFFIX
    ));
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(ModelSettings::parse(&text, &path)
            .map_err(|e| e.to_string())?
            .compact_vertices),
        Err(_) => Ok(false),
    }
}

/// A UDIM set's atlas and layout (Phase 75d): its tiles packed as [`ackee_asset::udim::pack`]
/// lays them out, cooked as one material texture under the pattern's own name with the
/// pattern's settings file applied, and the layout beside it, which the engine reads to make
/// the material's texture transform.
fn cook_udim(
    options: &CookOptions,
    root: &Path,
    pattern: &str,
    usage: TextureUsage,
) -> Result<Vec<CookedEntry>, String> {
    use ackee_asset::udim;
    let pattern_path = root.join(pattern);
    let tiles = udim::find_tiles(&pattern_path, Path::is_file);
    if tiles.is_empty() {
        return Err(format!(
            "`{pattern}` is a UDIM set, but no tile of it (`{}` onwards) is in the asset \
             directory",
            udim::tile_path(Path::new(pattern), udim::FIRST_TILE).display()
        ));
    }
    let mut source_size = 0;
    let mut images = Vec::new();
    for tile in tiles {
        let path = udim::tile_path(&pattern_path, tile);
        let bytes = std::fs::read(&path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        source_size += bytes.len() as u64;
        let image = ackee_asset::SourceImage::decode(&path, &bytes)
            .map_err(|e| format!("`{}`: {e}", path.display()))?;
        images.push((tile, image));
    }
    let (atlas, layout) = udim::pack(&images).map_err(|e| format!("`{pattern}`: {e}"))?;
    let settings = TextureSettings::load_for(&pattern_path).map_err(|e| e.to_string())?;
    let texture = CookedTexture::cook_source(
        &atlas,
        usage,
        &crate::texture_settings::processing(&settings),
        options.texture_target(),
    );
    let layout_name = udim::layout_name(pattern);
    Ok(vec![
        CookedEntry {
            name: pattern.to_owned(),
            kind: CookKind::Texture,
            source_size,
            data: ackee_asset::cooked::encode_texture(&texture),
            compress: true,
            meshlets: (0, 0),
            clusters: (0, 0),
        },
        CookedEntry {
            name: layout_name,
            kind: CookKind::Data,
            source_size: 0,
            data: layout.to_text().into_bytes(),
            compress: false,
            meshlets: (0, 0),
            clusters: (0, 0),
        },
    ])
}

/// The cook settings every file's cache key starts with: the cook's build, the cache format,
/// the options that change what a file cooks to, and the device the GPU jobs run on.
fn settings_key(options: &CookOptions) -> Vec<u8> {
    let mut key = ackee_assetdb::KeyBuilder::new();
    key.text(tool_version(
        options
            .derived_data
            .as_ref()
            .map(|cache| cache.local.as_path()),
    ))
    .number(u64::from(COOK_CACHE_VERSION))
    .flag(options.compress_textures)
    .flag(options.quantize_meshes)
    .flag(options.compress_animations)
    .flag(options.stream_textures)
    .number(u64::from(options.stream_min_size))
    .text(&device_key(options.tool_device))
    .flag(options.verify_gpu);
    // Only where it is on, so a cache from before Phase 75 still hits.
    if options.small_textures {
        key.text("small textures");
    }
    // The same way: a desktop cook's keys are what they were before ASTC.
    if options.textures_for_phones {
        key.text("textures for phones");
    }
    if let Some(encode) = &options.audio_encode {
        key.text(&format!("audio encode {encode:?}"));
    }
    key.finish().0.to_vec()
}

/// One entry's video memory once loaded: what it stores, for the kinds the GPU holds. A sprite
/// or UI image stored as its PNG is decoded to RGBA8, so it is its texels four times over.
fn video_memory_of(registry: &ackee_assetdb::Registry, source: &str, entry: &CookedEntry) -> u64 {
    if !entry.kind.in_video_memory() {
        return 0;
    }
    let encoded_image = entry.kind == CookKind::Texture
        && (entry.data.starts_with(b"\x89PNG") || entry.data.starts_with(&[0xff, 0xd8]));
    match registry.get(source).and_then(|r| r.facts.size) {
        Some((w, h)) if encoded_image => u64::from(w) * u64::from(h) * 4,
        _ => entry.data.len() as u64,
    }
}

/// Entry data this large is stored in the derived-data cache once by its contents, and the
/// entries name it (ADR 0161): the levels of a texture that twenty models carry cooked are one
/// copy, where each model's entries held their own and a project's cache grew to many times
/// its pack.
const SHARED_DATA_BYTES: usize = 64 << 10;

/// What [`encode_entries`]'s payload starts with: no count of entries is this large, so a
/// payload from before shared data reads as a miss rather than as nonsense.
const ENTRIES_FORMAT: u64 = u64::MAX - 0x5ed;

/// The cache key of a piece of shared entry data, from its contents.
fn shared_data_key(data: &[u8]) -> ackee_assetdb::CacheKey {
    let mut key = ackee_assetdb::KeyBuilder::new();
    key.text("cooked entry data").bytes(data);
    key.finish()
}

/// A file's cooked entries as the derived-data cache stores them, the large ones' data stored
/// in `cache` by its contents (where there is a cache) and named.
fn encode_entries(
    entries: &[CookedEntry],
    cache: Option<&ackee_assetdb::DerivedDataCache>,
) -> Vec<u8> {
    let mut out = ackee_assetdb::ddc::Writer::default();
    out.number(ENTRIES_FORMAT);
    out.number(entries.len() as u64);
    for entry in entries {
        out.text(&entry.name);
        out.number(
            CookKind::ALL
                .iter()
                .position(|k| *k == entry.kind)
                .expect("every kind is in ALL") as u64,
        );
        out.number(entry.source_size);
        out.number(u64::from(entry.compress));
        out.number(u64::from(entry.meshlets.0));
        out.number(u64::from(entry.meshlets.1));
        out.number(u64::from(entry.clusters.0));
        out.number(u64::from(entry.clusters.1));
        write_data(&mut out, &entry.data, cache);
    }
    out.0
}

/// Reads [`encode_entries`]'s bytes, the shared data from `cache`; `None` for anything it did
/// not write, or whose shared data is gone.
fn decode_entries(
    bytes: &[u8],
    cache: Option<&ackee_assetdb::DerivedDataCache>,
) -> Option<Vec<CookedEntry>> {
    let mut input = ackee_assetdb::ddc::Reader(bytes);
    if input.number()? != ENTRIES_FORMAT {
        return None;
    }
    let count = input.number()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let name = input.text()?.to_owned();
        let kind = *CookKind::ALL.get(usize::try_from(input.number()?).ok()?)?;
        let source_size = input.number()?;
        let compress = input.number()? != 0;
        let mut small = || -> Option<u32> { u32::try_from(input.number()?).ok() };
        let meshlets = (small()?, small()?);
        let clusters = (small()?, small()?);
        let data = read_data(&mut input, cache)?;
        entries.push(CookedEntry {
            name,
            kind,
            source_size,
            data,
            compress,
            meshlets,
            clusters,
        });
    }
    input.is_empty().then_some(entries)
}

/// A cooked texture as [`CookContext::cooked_image`] keeps it, its large levels stored by their
/// contents: the very data the files' own entries name.
fn encode_image(
    texture: &CookedTexture,
    cache: &ackee_assetdb::DerivedDataCache,
) -> Option<Vec<u8>> {
    let encoding = ackee_asset::TextureEncoding::ALL
        .iter()
        .position(|e| *e == texture.encoding)?;
    let mut out = ackee_assetdb::ddc::Writer::default();
    out.number(u64::from(texture.width));
    out.number(u64::from(texture.height));
    out.number(encoding as u64);
    out.number(texture.levels.len() as u64);
    for level in &texture.levels {
        write_data(&mut out, level, Some(cache));
    }
    Some(out.0)
}

/// Reads [`encode_image`]'s bytes; `None` for anything else, or whose levels are gone.
fn decode_image(bytes: &[u8], cache: &ackee_assetdb::DerivedDataCache) -> Option<CookedTexture> {
    let mut input = ackee_assetdb::ddc::Reader(bytes);
    let width = u32::try_from(input.number()?).ok()?;
    let height = u32::try_from(input.number()?).ok()?;
    let encoding =
        *ackee_asset::TextureEncoding::ALL.get(usize::try_from(input.number()?).ok()?)?;
    let levels = (0..input.number()?)
        .map(|_| read_data(&mut input, Some(cache)))
        .collect::<Option<_>>()?;
    let texture = CookedTexture {
        width,
        height,
        encoding,
        levels,
    };
    (input.is_empty() && texture.validate().is_ok()).then_some(texture)
}

/// Writes `data`, or where it is large and there is a cache, the key it is stored there under.
fn write_data(
    out: &mut ackee_assetdb::ddc::Writer,
    data: &[u8],
    cache: Option<&ackee_assetdb::DerivedDataCache>,
) {
    match cache.filter(|_| data.len() >= SHARED_DATA_BYTES) {
        Some(cache) => {
            let key = shared_data_key(data);
            if !cache.contains(&key) {
                cache.put(&key, data);
            }
            out.number(1);
            out.bytes(&key.0);
        }
        None => {
            out.number(0);
            out.bytes(data);
        }
    }
}

/// Reads what [`write_data`] wrote.
fn read_data(
    input: &mut ackee_assetdb::ddc::Reader<'_>,
    cache: Option<&ackee_assetdb::DerivedDataCache>,
) -> Option<Vec<u8>> {
    match input.number()? {
        0 => Some(input.bytes()?.to_vec()),
        1 => {
            let key = ackee_assetdb::CacheKey(input.bytes()?.try_into().ok()?);
            Some(cache?.get(&key)?.0)
        }
        _ => None,
    }
}

/// What every file's cook needs to see: the options, and what the whole asset set contains.
/// Shared by reference across the workers, so it is read-only by construction.
struct CookContext<'a> {
    options: &'a CookOptions,
    root: &'a Path,
    names: &'a [String],
    usages: &'a HashMap<String, TextureUsage>,
    hulls: &'a HashSet<String>,
    /// Models cooked as virtual geometry, by pack name.
    geometry: &'a HashSet<String>,
    /// Baked sky-exposure maps, by the pack name of the terrain manifest they belong to.
    exposure: &'a [(String, Vec<u8>)],
    /// Baked navigation, by the pack name of the scene it belongs to.
    navigation: &'a [(String, Vec<u8>)],
    /// World partitions (Phase 77): each partitioned scene's cells, index and HLOD files.
    partitions: &'a [(String, crate::far_field_build::BuiltPartition)],
    /// Packed sprite atlases.
    atlases: &'a SpriteAtlases,
    scene_name: &'a Option<String>,
    input_name: &'a Option<String>,
    /// The asset registry: every file's hash and dependencies, what the cache keys are made of.
    registry: &'a ackee_assetdb::Registry,
    /// Images that models keep in files of their own, cooked once for every model that names
    /// them (ADR 0161).
    model_images: ModelImages,
    derived_data: Option<&'a ackee_assetdb::DerivedDataCache>,
    /// [`settings_key`], with a cache.
    settings: Vec<u8>,
    /// [`device_key`], with a cache.
    device: String,
}

impl CookContext<'_> {
    fn check_references(&self, file: &str, references: Vec<impl AsRef<str>>) -> Result<(), String> {
        // The line, for the message: the first that names the reference.
        let line = |reference: &str| {
            std::fs::read_to_string(self.root.join(file))
                .ok()
                .and_then(|text| ackee_assetdb::refs::line_of(&text, reference))
                .map(|line| format!(" (line {line})"))
                .unwrap_or_default()
        };
        for reference in references {
            let reference = reference.as_ref();
            let inside = pack_name(self.root, Path::new(reference)).map_err(|_| {
                format!(
                    "`{file}` uses `{reference}`, which is outside the asset directory `{}`{}",
                    self.root.display(),
                    line(reference)
                )
            })?;
            // A UDIM set (Phase 75d) exists when its first tile row has a tile in it.
            let udim_set = ackee_asset::udim::is_udim(&inside)
                && (ackee_asset::udim::FIRST_TILE..=ackee_asset::udim::LAST_TILE).any(|tile| {
                    let tile = ackee_asset::udim::tile_path(Path::new(&inside), tile);
                    self.names.contains(&tile.to_string_lossy().into_owned())
                });
            if !self.names.contains(&inside) && !udim_set {
                return Err(format!(
                    "`{file}` uses `{reference}`, which does not exist{}",
                    line(reference)
                ));
            }
        }
        Ok(())
    }

    /// The derived-data cache's key for a file (Phase 73d): the settings, the file's own bytes
    /// (without its header), what the cook worked out about it from the scene, and the bytes of
    /// everything it reads -- its dependency closure, hard and soft, its side-cars, the asset a
    /// side-car belongs to and a terrain's tiles. `None` without a cache.
    fn key(&self, name: &str) -> Option<ackee_assetdb::CacheKey> {
        self.derived_data?;
        let record = self.registry.get(name)?;
        let mut key = ackee_assetdb::KeyBuilder::new();
        key.bytes(&self.settings).text(name).text(&record.hash);
        key.text(&format!("{:?}", self.usages.get(name)))
            .flag(self.hulls.contains(name))
            .flag(self.geometry.contains(name))
            .flag(self.scene_name.as_deref() == Some(name))
            .flag(self.input_name.as_deref() == Some(name))
            .flag(ackee_audio::stream_marker(&self.root.join(name)).is_file());
        let baked = |list: &[(String, Vec<u8>)]| {
            list.iter()
                .find(|(owner, _)| owner == name)
                .map(|(_, bytes)| ackee_assetdb::content_hash(bytes))
                .unwrap_or_default()
        };
        key.text(&baked(self.exposure))
            .text(&baked(self.navigation));
        let pages = self
            .atlases
            .pages
            .iter()
            .find(|(atlas, _)| atlas == name)
            .map(|(_, pages)| {
                pages
                    .iter()
                    .map(|(page, data)| format!("{page}={}", ackee_assetdb::content_hash(data)))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        key.text(&pages);
        let mut inputs: std::collections::BTreeSet<String> =
            self.registry.closure(name, true).into_iter().collect();
        if let Some(owner) = self.registry.owner(name) {
            inputs.insert(owner.clone());
            inputs.extend(self.registry.closure(&owner, true));
            inputs.remove(name);
        }
        if let Some(stem) = name.strip_suffix(ackee_terrain::MANIFEST_SUFFIX) {
            let tiles = format!("{stem}_tiles/");
            inputs.extend(
                self.registry
                    .assets
                    .range(tiles.clone()..)
                    .take_while(|(path, _)| path.starts_with(&tiles))
                    .map(|(path, _)| path.clone()),
            );
        }
        key.number(inputs.len() as u64);
        for input in &inputs {
            let hash = self
                .registry
                .get(input)
                .map_or("missing", |r| r.hash.as_str());
            key.text(input).text(hash);
        }
        Some(key.finish())
    }

    /// An image cooked to a texture, kept in the derived-data cache under what makes it and no
    /// more: the image's bytes, how it is cooked, the device, and the code of the crates that
    /// cook one ([`ackee_asset::COOK_CODE`]) rather than the whole build. A file's own entries go
    /// with any rebuild of the engine; compressing every image again for a change to, say, the
    /// renderer is most of a big project's cook for the same bytes.
    fn cooked_image(
        &self,
        hash: Option<&str>,
        usage: TextureUsage,
        processing: &ackee_asset::TextureProcessing,
        make: impl FnOnce() -> Result<CookedTexture, String>,
    ) -> Result<CookedTexture, String> {
        let (Some(cache), Some(hash), Some(code)) =
            (self.derived_data, hash, ackee_asset::COOK_CODE)
        else {
            return make();
        };
        if self.options.verify_gpu {
            return make();
        }
        let mut key = ackee_assetdb::KeyBuilder::new();
        key.text("cooked image")
            .number(u64::from(COOK_CACHE_VERSION))
            .text(code)
            .text(hash)
            .text(&format!("{usage:?} {processing:?}"))
            .text(&format!("{:?}", self.options.texture_target()))
            .text(&self.device);
        let key = key.finish();
        if let Some(texture) = cache
            .get(&key)
            .and_then(|(bytes, _)| decode_image(&bytes, cache))
        {
            return Ok(texture);
        }
        let texture = make()?;
        if let Some(bytes) = encode_image(&texture, cache) {
            cache.put(&key, &bytes);
        }
        Ok(texture)
    }

    /// The cached entries for a key, and whether they came from the shared directory.
    fn cached(&self, key: &ackee_assetdb::CacheKey) -> Option<(Vec<CookedEntry>, bool)> {
        let (bytes, shared) = self.derived_data?.get(key)?;
        decode_entries(&bytes, self.derived_data).map(|entries| (entries, shared))
    }
}

/// The images models keep in files of their own, cooked for a usage, shared by the models that
/// name the same file for the same usage: a vehicle's parts and their levels of detail name the
/// same few sheets, and a map's tiles the same ground, so each sheet is decoded and compressed
/// once rather than once a model (ADR 0161).
///
/// A stretch of batches' images are cooked before its files ([`ModelImages::prepare`]), so no worker ever
/// waits on another's image: a worker waiting inside the task pool runs other tasks, and one
/// that picked up a model naming the image it was itself cooking would wait on itself. The cook
/// goes through the files in name order, a folder's models together; what the next stretch may
/// still want is kept up to [`MODEL_IMAGE_CACHE_BYTES`], its own images and those of the one
/// before whatever they come to. A model whose image is not here cooks it itself, to the same bytes.
#[derive(Default)]
struct ModelImages {
    state: std::sync::Mutex<ModelImagesState>,
}

#[derive(Default)]
struct ModelImagesState {
    /// Each cooked image, its size and the stretch that last wanted it.
    cooked: HashMap<(PathBuf, TextureUsage), (std::sync::Arc<CookedTexture>, u64, usize)>,
    bytes: u64,
}

/// How many batches' images are cooked together, ahead of the batches.
const IMAGES_AHEAD: usize = 4;

/// Threads images are cooked on: each decodes one and then mostly waits for the GPU, so they are
/// not the pool's workers, which cook the batch before meanwhile.
const IMAGE_THREADS: usize = 6;

/// Maps over `items` on [`IMAGE_THREADS`] threads, the results in the items' order.
fn on_image_threads<T: Send, R: Send>(
    items: Vec<T>,
    body: impl Fn(T) -> R + Send + Sync,
) -> Vec<R> {
    let threads = IMAGE_THREADS.min(ackee_core::tasks::thread_count());
    if threads <= 1 || items.len() <= 1 {
        return items.into_iter().map(body).collect();
    }
    let count = items.len();
    let queue = std::sync::Mutex::new(items.into_iter().enumerate());
    let done = std::sync::Mutex::new(Vec::with_capacity(count));
    std::thread::scope(|scope| {
        for _ in 0..threads.min(count) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((index, item)) = next else { break };
                    let result = body(item);
                    done.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((index, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

/// What [`ModelImages`] keeps beyond what the stretches in hand want.
const MODEL_IMAGE_CACHE_BYTES: u64 = 384 << 20;

impl ModelImages {
    /// Cooks the images the models in `stretch` (number `index`) name that are not cooked yet,
    /// and lets go of the oldest that no model of it or of the stretch before, which is being
    /// cooked meanwhile, wants once the cache is past its size. Errors are left for the model's own cook to report.
    fn prepare(&self, context: &CookContext<'_>, stretch: &[Vec<(String, PathBuf)>], index: usize) {
        let models: Vec<&(String, PathBuf)> = stretch
            .iter()
            .flatten()
            .filter(|(name, _)| {
                (name.ends_with(".gltf") || name.ends_with(".glb"))
                    && !context.geometry.contains(name)
            })
            .collect();
        let named: Vec<Vec<(PathBuf, TextureUsage)>> =
            ackee_core::tasks::par_map(models, |(_, path)| {
                ackee_asset::gltf_image_files(path)
                    .map(|images| {
                        images
                            .into_iter()
                            .filter_map(|(file, usage)| Some((file?, usage)))
                            .filter(|(_, usage)| usage.is_material())
                            .collect()
                    })
                    .unwrap_or_default()
            });
        let mut wanted: Vec<(PathBuf, TextureUsage)> = named.into_iter().flatten().collect();
        wanted.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| format!("{:?}", a.1).cmp(&format!("{:?}", b.1)))
        });
        wanted.dedup();
        let missing: Vec<(PathBuf, TextureUsage)> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            wanted
                .iter()
                .filter(|key| match state.cooked.get_mut(*key) {
                    Some(entry) => {
                        entry.2 = index;
                        false
                    }
                    None => true,
                })
                .cloned()
                .collect()
        };
        let options = context.options;
        let cooked = on_image_threads(missing, |(file, usage)| {
            let hash = pack_name(context.root, &file)
                .ok()
                .and_then(|name| Some(context.registry.get(&name)?.hash.clone()));
            let texture = context
                .cooked_image(
                    hash.as_deref(),
                    usage,
                    &ackee_asset::TextureProcessing::default(),
                    || {
                        let image = ackee_asset::load_image(&file).map_err(|e| e.to_string())?;
                        ackee_asset::cooked::cook_model_image_on(
                            &image,
                            usage,
                            options.texture_target(),
                            options.tool_device,
                            options.verify_gpu,
                        )
                    },
                )
                .ok();
            ((file, usage), texture)
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (key, texture) in cooked {
            let Some(texture) = texture else { continue };
            let bytes: u64 = texture.levels.iter().map(|l| l.len() as u64).sum();
            state.bytes += bytes;
            state
                .cooked
                .insert(key, (std::sync::Arc::new(texture), bytes, index));
        }
        while state.bytes > MODEL_IMAGE_CACHE_BYTES {
            let oldest = state
                .cooked
                .iter()
                .filter(|(_, (_, _, stretch))| *stretch + 1 < index)
                .min_by(|a, b| (a.1.2, &a.0.0).cmp(&(b.1.2, &b.0.0)))
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            if let Some((_, bytes, _)) = state.cooked.remove(&oldest) {
                state.bytes -= bytes;
            }
        }
    }

    /// `file` cooked for `usage`, where [`Self::prepare`] cooked it.
    fn get(&self, file: &Path, usage: TextureUsage) -> Option<std::sync::Arc<CookedTexture>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .cooked
            .get(&(file.to_owned(), usage))
            .map(|(texture, ..)| texture.clone())
    }
}

/// A model to cook, with the images it keeps in files of their own read in: decoded where the
/// model is cooked as virtual geometry, whose proxy carries its images as they are, and
/// otherwise cooked through `images`, once a file and usage for the whole cook (ADR 0161).
/// Images no material samples are decoded, as they always were.
fn model_to_cook(
    context: &CookContext<'_>,
    name: &str,
    path: &Path,
) -> Result<ackee_asset::ModelData, String> {
    let (mut model, files) = ackee_asset::load_gltf_deferred(path).map_err(|e| e.to_string())?;
    let usages = ackee_asset::cooked::model_image_usages(&model);
    for ((image, file), usage) in model.images.iter_mut().zip(&files).zip(usages) {
        let Some(file) = file else { continue };
        let decode = || ackee_asset::load_image(file).map_err(|e| format!("`{name}`: {e}"));
        let shared = (usage.is_material() && !context.geometry.contains(name))
            .then(|| context.model_images.get(file, usage))
            .flatten();
        *image = match shared {
            Some(cooked) => TextureData::Cooked((*cooked).clone()),
            // Not prepared, or a model the cache leaves alone: decoded, and cooked with the
            // rest of the model's images as it always was.
            None => TextureData::Image(decode()?),
        };
    }
    Ok(model)
}

/// One cooked pack entry, before it is written.
struct CookedEntry {
    name: String,
    kind: CookKind,
    source_size: u64,
    data: Vec<u8>,
    compress: bool,
    /// Models only; see [`CookedFile::meshlets`].
    meshlets: (u32, u32),
    /// Virtual geometry only; see [`CookedFile::clusters`].
    clusters: (u32, u32),
}

/// Cooks one file. Usually one entry; a model with a convex hull gives the hull first, which is
/// the order the serial cook produced them in.
fn cook_one(
    context: &CookContext<'_>,
    name: &str,
    path: &Path,
) -> Result<Vec<CookedEntry>, String> {
    let mut out = Vec::new();
    let mut meshlets = (0, 0);
    let mut bytes = std::fs::read(path).map_err(|e| format!("cannot read `{name}`: {e}"))?;
    // A RON asset's `//@` header -- its id, tags, licence and reference ids (Phase 73a) -- is
    // the tools' and never reaches a pack, so a file with one cooks to the bytes it did without.
    if ackee_assetdb::meta::keeps_header(name) {
        let header = ackee_assetdb::meta::header_len(&bytes);
        bytes.drain(..header);
    }
    let source_size = bytes.len() as u64;
    let extension = Path::new(&name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (kind, data, compress) = match extension.as_str() {
        "gltf" | "glb" => {
            let mut model = model_to_cook(context, name, path)?;
            if context.hulls.contains(name) {
                let hull = crate::game::collision_mesh(&model, true)
                    .map_err(|e| format!("`{name}`: {e}"))?;
                let points: Vec<[f32; 3]> = hull.vertices.iter().map(|v| v.to_array()).collect();
                let hull_name = format!("{name}.hull");
                let data = ackee_asset::cooked::encode_hull(&points);
                // Before the model, which is the order the serial cook produced them in.
                out.push(CookedEntry {
                    name: hull_name,
                    kind: CookKind::ConvexHull,
                    source_size: 0,
                    data,
                    compress: true,
                    meshlets: (0, 0),
                    clusters: (0, 0),
                });
            }
            if context.geometry.contains(name) {
                out.extend(cook_virtual_geometry(context, name, &model, &bytes)?);
            }
            ackee_asset::cooked::cook_model_textures_on(
                &mut model,
                context.options.texture_target(),
                context.options.tool_device,
                context.options.verify_gpu,
            )
            .map_err(|e| format!("`{name}`: {e}"))?;
            // The masked primitives' opacity micromaps, from the textures as they were just
            // cooked: what the GPU will sample is what is baked.
            out.extend(cook_micromaps(context, name, &model)?);
            // Its images' top levels as side entries of their own, which a renderer with a
            // texture budget reads when a frame asks for them.
            if context.options.stream_textures {
                let side = ackee_asset::cooked::stream_model_images(
                    &mut model,
                    name,
                    context.options.stream_min_size,
                )
                .map_err(|e| format!("`{name}`: {e}"))?;
                out.extend(side.into_iter().map(level_entry));
            }
            // Characters are snapped onto the sixteen-bit grids the encoder can store small.
            // It leaves every other mesh exactly as it is, so the robot's cooked bytes are
            // the bytes it has always had.
            if context.options.quantize_meshes {
                ackee_asset::cooked::quantize_character_meshes(&mut model);
            }
            // A model whose settings ask for smaller vertices (Phase 75e) is given the compact
            // layout's precision here, once; every other model is left alone.
            if compact_vertices(context.root, name)? {
                for primitive in &mut model.primitives {
                    ackee_asset::compact_vertex::quantize_mesh(&mut primitive.mesh);
                }
            }
            // And the keys a clip can be rebuilt from without anyone seeing the difference go,
            // for a project that has asked for that. Before the encode, so the pack holds the
            // reduced clips rather than the originals.
            if context.options.compress_animations {
                ackee_asset::animation_compression::compress_animations(
                    &mut model.animations,
                    &ackee_asset::animation_compression::AnimationTolerance::default(),
                );
            }
            // The importer cut them; count them here so `ackee cook` can say what a pack costs
            // the GPU-driven path.
            meshlets = model
                .primitives
                .iter()
                .filter_map(|p| p.mesh.meshlets.as_ref())
                .fold((0, 0), |(count, triangles), m| {
                    (
                        count + m.meshlets.len() as u32,
                        triangles + m.triangle_count() as u32,
                    )
                });
            (
                CookKind::Model,
                ackee_asset::cooked::encode_model(&model),
                true,
            )
        }
        extension if ackee_asset::TEXTURE_EXTENSIONS.contains(&extension) => {
            let decode =
                || ackee_asset::SourceImage::decode(path, &bytes).map_err(|e| e.to_string());
            match context.usages.get(name).filter(|usage| usage.is_material()) {
                Some(&usage) => {
                    // A texture with no settings file cooks as textures always have: with the
                    // default processing and an eight-bit source, `cook_source` is `cook`.
                    let settings = TextureSettings::load_for(path).map_err(|e| e.to_string())?;
                    let mut processing = crate::texture_settings::processing(&settings);
                    if context.options.small_textures
                        && processing.compression == ackee_asset::TextureCompression::Auto
                    {
                        processing.compression = ackee_asset::TextureCompression::Small;
                    }
                    let hash = context.registry.get(name).map(|r| r.hash.as_str());
                    let texture = context.cooked_image(hash, usage, &processing, || {
                        CookedTexture::cook_source_on(
                            &decode()?,
                            usage,
                            &processing,
                            context.options.texture_target(),
                            context.options.tool_device,
                            context.options.verify_gpu,
                        )
                        .map(|(texture, _)| texture)
                        .map_err(|e| format!("`{name}`: {e}"))
                    })?;
                    let streamed = context
                        .options
                        .stream_textures
                        .then(|| {
                            StreamedTexture::from_cooked(&texture, context.options.stream_min_size)
                        })
                        .flatten();
                    match streamed {
                        // Its top levels as side entries, its tail and their hashes as the
                        // texture (version 2).
                        Some(streamed) => {
                            let side = ackee_asset::cooked::streamed_side_entries(&streamed, name)
                                .map_err(|e| format!("`{name}`: {e}"))?;
                            out.extend(side.into_iter().map(level_entry));
                            (
                                CookKind::Texture,
                                ackee_asset::cooked::encode_streamed_texture(&streamed),
                                true,
                            )
                        }
                        None => (
                            CookKind::Texture,
                            ackee_asset::cooked::encode_texture(&texture),
                            true,
                        ),
                    }
                }
                // Sprites and UI images load their first level as they are. PNG, JPEG and
                // WebP are already compressed as far as the pack can tell; TGA, TIFF, DDS and
                // EXR often are not.
                None => {
                    // Read to be sure it can be, which a game would otherwise find out.
                    decode()?;
                    let compressed = matches!(extension, "png" | "jpg" | "jpeg" | "webp");
                    (CookKind::Texture, bytes, !compressed)
                }
            }
        }
        "biome" => {
            ackee_terrain::BiomeMap::decode(&bytes).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Data, bytes, true)
        }
        "ron" if name.ends_with(".sky.ron") => {
            // A sky asset (Phase 50): cooked here, under its own name, to its lighting and
            // its backdrop -- BC6H where the cook compresses textures, a face at a time, up
            // to 4096 a face -- so a scene that names it loads the cooked sky from the pack.
            let text = utf8(name, &bytes)?;
            let asset =
                ackee_asset::sky::SkyAsset::parse(text).map_err(|e| format!("`{name}`: {e}"))?;
            let source = ackee_asset::sky::load_source(&asset, path)
                .map_err(|e| format!("`{name}`: {e}"))?;
            // On the device the cook was asked for (Phase 57c): the GPU's sky is held to the
            // CPU's within its tolerances, so `auto` keeps the CPU.
            let (sky, _) = ackee_asset::sky::cook_with_on(
                &asset,
                &source,
                context.options.texture_target(),
                context.options.tool_device,
                context.options.verify_gpu,
            )
            .map_err(|e| format!("`{name}`: {e}"))?;
            (
                CookKind::Environment,
                ackee_asset::cooked::encode_sky(&sky),
                true,
            )
        }
        "reflection" => {
            // A reflection probe's captured cube (Phase 50f), already a cooked environment:
            // checked, and packed as it is.
            ackee_asset::cooked::decode_environment(&bytes)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Environment, bytes, true)
        }
        "hdr" => {
            let image = ackee_asset::environment::HdrImage::decode(&bytes)
                .map_err(|e| format!("cannot decode `{name}`: {e}"))?;
            let environment = ackee_asset::environment::Environment::from_equirectangular(
                &image,
                Default::default(),
            );
            (
                CookKind::Environment,
                ackee_asset::cooked::encode_environment(&environment),
                true,
            )
        }
        "cube" => {
            let text = utf8(name, &bytes)?;
            let lut = ackee_asset::lut::parse_cube(text).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Lut, ackee_asset::lut::encode_lut(&lut), true)
        }
        "probes" => {
            ackee_asset::cooked::decode_light_probes(&bytes)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::LightProbes, bytes, true)
        }
        // A groom is strand geometry, and the pack keeps the bytes it was given: what the cook
        // can say about one is whether it is a groom and whether the whole of it is there.
        "ackhair" => {
            ackee_scene::character::validate_groom(&bytes).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Groom, bytes, true)
        }
        ackee_terrain::TILE_EXTENSION => {
            ackee_terrain::TileData::decode(&bytes).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::TerrainTile, bytes, true)
        }
        // A sound marked to stream (`<sound>.stream`, Phase 39b) is stored as it is, so the
        // player reads it from the pack a piece at a time; a compressed entry could only be
        // read whole. The formats that compress themselves gain nothing from LZ4 anyway.
        // With `[audio.cook]` (Phase 83b) a WAV or FLAC source is encoded to Ogg Vorbis, under
        // its own name so nothing that names it changes, and stored as it is: Ogg compresses
        // itself, and a sound that streams is read from the pack a piece at a time.
        "wav" | "flac" if context.options.audio_encode.is_some() => {
            let settings = context.options.audio_encode.unwrap_or_default();
            let encoded = ackee_audio::encode::encode_source(&bytes, &settings)
                .map_err(|e| format!("cannot encode `{name}`: {e}"))?;
            (CookKind::Sound, encoded.bytes, false)
        }
        "wav" => (
            CookKind::Sound,
            bytes,
            !ackee_audio::stream_marker(path).is_file(),
        ),
        "ogg" | "flac" | "mp3" => (CookKind::Sound, bytes, false),
        "ttf" | "otf" => (CookKind::Font, bytes, true),
        "ron" if Some(name) == context.scene_name.as_deref() => {
            let text = utf8(name, &bytes)?;
            let scene = SceneFile::parse(text, path)
                .and_then(|scene| scene.resolve_prefabs(context.root))
                .map_err(|e| e.to_string())?;
            context.check_references(
                name,
                scene
                    .entities
                    .iter()
                    .flat_map(asset_references)
                    .chain(scene.environment.skybox.as_deref().map(Cow::Borrowed))
                    .chain(scene.environment.grading.lut.as_deref().map(Cow::Borrowed))
                    .collect(),
            )?;
            check_inline_materials(name, &scene.entities)?;
            (CookKind::Scene, bytes, true)
        }
        "ron" if Some(name) == context.input_name.as_deref() => {
            ackee_platform::InputMap::load(path)?;
            (CookKind::InputMap, bytes, true)
        }
        "ron" if name == ackee_gameplay::tags::TAGS_FILE => {
            let text = utf8(name, &bytes)?;
            ackee_gameplay::tags::TagRegistry::parse(text).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Tags, bytes, true)
        }
        "ron" if name.ends_with(ackee_gameplay::effects::EFFECT_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_gameplay::effects::EffectDesc::parse(text)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Effect, bytes, true)
        }
        // Every cell of the right type for its column, an error naming the line; and every
        // asset cell an asset there is.
        "ron" if name.ends_with(ackee_gameplay::tables::TABLE_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            let table = ackee_gameplay::tables::DataTable::parse(text)
                .map_err(|e| format!("`{name}`: {e}"))?;
            context.check_references(name, table_assets(&table))?;
            (CookKind::DataTable, bytes, true)
        }
        "ron" if name.ends_with(ackee_scene::format::MODEL_SETTINGS_SUFFIX) => {
            // Already parsed, and its model already checked, by `virtual_models`; stored so a
            // packaged game reads the same settings the cook did.
            (CookKind::ModelSettings, bytes, true)
        }
        "ron" if name.starts_with(&format!("{}/", ackee_scene::strings::STRINGS_DIR)) => {
            let text = utf8(name, &bytes)?;
            ackee_scene::strings::StringTable::parse(text).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Strings, bytes, true)
        }
        "ron" if name.ends_with(".fracture.ron") => {
            // The asset root: the file's path less its name's components.
            let depth = Path::new(name).components().count();
            let root = path
                .ancestors()
                .nth(depth)
                .ok_or_else(|| format!("`{name}`: no asset root above it"))?;
            let (_, collection) = crate::destruction::build_collection(root, name)?;
            out.push(CookedEntry {
                name: crate::destruction::collection_name(name),
                kind: CookKind::Fracture,
                source_size: 0,
                data: collection.to_ron().into_bytes(),
                compress: true,
                meshlets: (0, 0),
                clusters: (0, 0),
            });
            (CookKind::Fracture, bytes, true)
        }
        "ron" if name.ends_with(".vat.ron") => {
            let depth = Path::new(name).components().count();
            let root = path
                .ancestors()
                .nth(depth)
                .ok_or_else(|| format!("`{name}`: no asset root above it"))?;
            let (asset, _, _) = crate::render_extras::bake_vat(root, name)?;
            out.push(CookedEntry {
                name: crate::render_extras::cooked_name(name),
                kind: CookKind::Vat,
                source_size: 0,
                data: asset.to_bytes(),
                compress: true,
                meshlets: (0, 0),
                clusters: (0, 0),
            });
            (CookKind::Vat, bytes, true)
        }
        "ron" if name.ends_with(ackee_graph::SYNTH_GRAPH_EXTENSION) => {
            let depth = Path::new(name).components().count();
            let root = path
                .ancestors()
                .nth(depth)
                .ok_or_else(|| format!("`{name}`: no asset root above it"))?;
            crate::synths::load_program(root, name)?;
            (CookKind::Synth, bytes, true)
        }
        "ron" if name.ends_with(".flare.ron") => {
            let text = utf8(name, &bytes)?;
            ackee_scene::render_extras::FlareDesc::parse(text)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Flare, bytes, true)
        }
        "ron" if name.ends_with(".post.ron") => {
            let depth = Path::new(name).components().count();
            let root = path
                .ancestors()
                .nth(depth)
                .ok_or_else(|| format!("`{name}`: no asset root above it"))?;
            crate::render_extras::load_post_effect(root, name)?;
            (CookKind::PostEffect, bytes, true)
        }
        "ron" if name.ends_with(ackee_2d::tileset::TILESET_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_2d::tileset::TileSet::parse(text).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::TileSet, bytes, true)
        }
        "ron" if name.ends_with(".physmat.ron") => {
            let text = utf8(name, &bytes)?;
            PhysicsMaterialDesc::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::PhysicsMaterial, bytes, true)
        }
        "ron" if name.ends_with(ackee_scene::character::CHARACTER_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            let character = CharacterAsset::parse(text, path).map_err(|e| e.to_string())?;
            context.check_references(name, character.references())?;
            (CookKind::Character, bytes, true)
        }
        "ron" if name.ends_with(".ragdoll.ron") => {
            let text = utf8(name, &bytes)?;
            ackee_ragdoll::RagdollAsset::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::Ragdoll, bytes, true)
        }
        // Compiled, not merely parsed: an animation graph that will not compile is a
        // character that stands at rest, and the diagnostics are what say why.
        "ron" if name.ends_with(ackee_graph::ANIMATION_GRAPH_EXTENSION) => {
            crate::animation_graph::compile_animation_graph(path)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::AnimationGraph, bytes, true)
        }
        "ron" if name.ends_with(ackee_anim::RIG_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_anim::RigAsset::parse(text, path).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Rig, bytes, true)
        }
        "ron" if name.ends_with(ackee_anim::RETARGET_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_anim::RetargetProfile::parse(text, path).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Retarget, bytes, true)
        }
        "ron" if name.ends_with(ackee_anim::face::FACECAP_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_anim::face::FacePerformance::parse(text, path)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::FaceCapture, bytes, true)
        }
        "ron" if name.ends_with(ackee_anim::face::FACEMAP_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_anim::face::FaceMap::parse(text, path).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::FaceMap, bytes, true)
        }
        "ron" if name.ends_with(ackee_terrain::FOLIAGE_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            let layer =
                ackee_terrain::FoliageLayer::parse(text, path).map_err(|e| e.to_string())?;
            context.check_references(name, layer.mesh_files().collect())?;
            (CookKind::Foliage, bytes, true)
        }
        "ron" if name.ends_with(ackee_terrain::MANIFEST_SUFFIX) => {
            // Loading reads every tile (beside the manifest, so inside the asset directory)
            // and checks it against the hash the manifest records, which is also the hash
            // of the tile's pack entry.
            let terrain = ackee_terrain::TerrainAsset::load(path).map_err(|e| e.to_string())?;
            terrain
                .check_seams()
                .map_err(|e| format!("`{name}`: {e}"))?;
            context.check_references(
                name,
                terrain
                    .manifest
                    .layers
                    .iter()
                    .flat_map(|layer| layer.texture_files())
                    .flatten()
                    .chain(terrain.manifest.ground_map.as_deref())
                    .collect(),
            )?;
            check_terrain_texture_sizes(context.root, name, &terrain.manifest)?;
            context.check_references(
                name,
                terrain
                    .manifest
                    .grass
                    .iter()
                    .map(|grass| grass.foliage.as_str())
                    .chain(terrain.manifest.trees.iter().map(String::as_str))
                    .collect(),
            )?;
            if let Some((_, map)) = context.exposure.iter().find(|(terrain, _)| terrain == name) {
                // Before the manifest, as the hull goes before its model.
                out.push(CookedEntry {
                    name: ackee_asset::cooked::sky_exposure_name(name),
                    kind: CookKind::SkyExposure,
                    source_size: 0,
                    data: map.clone(),
                    compress: true,
                    meshlets: (0, 0),
                    clusters: (0, 0),
                });
            }
            (CookKind::Terrain, bytes, true)
        }
        "ron" if name.ends_with(ackee_scene::character::SHAPES_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_scene::character::ShapesSidecar::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::CharacterSidecar, bytes, true)
        }
        "ron" if name.ends_with(ackee_scene::character::LODS_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_scene::character::LodsSidecar::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::CharacterSidecar, bytes, true)
        }
        "ron" if name.ends_with(ackee_scene::character::CLOTH_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_scene::character::ClothSidecar::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::CharacterSidecar, bytes, true)
        }
        "ron" if name.ends_with(ackee_2d::atlas::ATLAS_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            ackee_2d::atlas::AtlasDesc::parse(text).map_err(|e| format!("`{name}`: {e}"))?;
            if let Some((_, pages)) = context
                .atlases
                .pages
                .iter()
                .find(|(atlas, _)| atlas == name)
            {
                // Before the atlas, as the hull goes before its model.
                for (page, data) in pages {
                    out.push(CookedEntry {
                        name: page.clone(),
                        kind: CookKind::AtlasPage,
                        source_size: 0,
                        data: data.clone(),
                        compress: false,
                        meshlets: (0, 0),
                        clusters: (0, 0),
                    });
                }
            }
            (CookKind::SpriteAtlas, bytes, true)
        }
        "ron" if name.ends_with(TEXTURE_SETTINGS_SUFFIX) => {
            let text = utf8(name, &bytes)?;
            TextureSettings::parse(text, path).map_err(|e| e.to_string())?;
            // Settings for a texture that is not there are settings for nothing, which is
            // usually a texture renamed without its settings file.
            let texture = name
                .strip_suffix(TEXTURE_SETTINGS_SUFFIX)
                .unwrap_or_default();
            if !context.names.iter().any(|n| n == texture) {
                return Err(format!(
                    "`{name}` holds the settings of `{texture}`, which does not exist"
                ));
            }
            // In the pack beside the texture, because the Downlevel size limit is applied
            // when the texture is loaded rather than when it is cooked.
            (CookKind::TextureSettings, bytes, true)
        }
        "ron" if name.ends_with(".material.ron") => {
            let text = utf8(name, &bytes)?;
            let material = MaterialDesc::parse(text, path).map_err(|e| e.to_string())?;
            context.check_references(
                name,
                material
                    .texture_files()
                    .into_iter()
                    .chain(material.diffusion_files())
                    .flatten()
                    // A material instance's parent and its texture parameters (Phase 74).
                    .chain(material.parent.as_deref())
                    .chain(
                        material
                            .parameters
                            .values()
                            .filter_map(|value| match value {
                                ackee_scene::format::GraphParameter::Texture(file) => {
                                    Some(file.as_str())
                                }
                                _ => None,
                            }),
                    )
                    .collect(),
            )?;
            (CookKind::Material, bytes, true)
        }
        // A material graph (Phase 74): compiled for both tiers when it is cooked, so a graph
        // that cannot be drawn fails the cook with its node and reason, not the game at start.
        "ron" if name.ends_with(ackee_graph::MATERIAL_GRAPH_EXTENSION) => {
            let depth = Path::new(name).components().count();
            let root = path
                .ancestors()
                .nth(depth)
                .ok_or_else(|| format!("`{name}`: no asset root above it"))?;
            let text = utf8(name, &bytes)?;
            let asset = ackee_graph::GraphAsset::parse(text, path).map_err(|e| e.to_string())?;
            if !asset.is_material() {
                return Err(format!("`{name}` is not a material graph"));
            }
            crate::material_graphs::compile_graph(&asset, &Default::default(), &|p| {
                crate::material_graphs::load_graph(root, p)
            })
            .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Data, bytes, true)
        }
        "ron" if name.starts_with("prefabs/") => {
            let probe = SceneFile {
                entities: vec![EntityDesc {
                    prefab: Some(name.to_owned()),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let resolved = probe
                .resolve_prefabs(context.root)
                .map_err(|e| e.to_string())?;
            context.check_references(
                name,
                resolved
                    .entities
                    .iter()
                    .flat_map(asset_references)
                    .collect(),
            )?;
            check_inline_materials(name, &resolved.entities)?;
            (CookKind::Prefab, bytes, true)
        }
        "ron" if name.ends_with(".water.ron") => {
            // A body of water (Phase 52) and the flow painted over it (52b), which lives in
            // the same file: checked as the game will read it, and stored as it is.
            ackee_water::WaterBody::parse(utf8(name, &bytes)?)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::Data, bytes, true)
        }
        _ => {
            utf8(name, &bytes)?;
            (CookKind::Data, bytes, true)
        }
    };
    // A partitioned scene's cells, index and HLOD (Phase 77), before the scene as its
    // navigation is; the HLOD's proxies cooked as models are.
    if let Some((_, built)) = context.partitions.iter().find(|(scene, _)| scene == name) {
        for (file, bytes) in &built.files {
            out.push(match file.ends_with(".glb") {
                true => cook_generated_model(context, file, bytes)?,
                false => CookedEntry {
                    name: file.clone(),
                    kind: CookKind::Data,
                    source_size: bytes.len() as u64,
                    data: bytes.clone(),
                    compress: true,
                    meshlets: (0, 0),
                    clusters: (0, 0),
                },
            });
        }
    }
    if let Some((_, nav)) = context.navigation.iter().find(|(scene, _)| scene == name) {
        // Before the scene, as the hull goes before its model.
        out.push(CookedEntry {
            name: navigation_name(name),
            kind: CookKind::Navigation,
            source_size: 0,
            data: nav.clone(),
            compress: true,
            meshlets: (0, 0),
            clusters: (0, 0),
        });
    }
    out.push(CookedEntry {
        name: name.to_owned(),
        kind,
        source_size,
        data,
        compress,
        meshlets,
        clusters: (0, 0),
    });
    Ok(out)
}

/// A streamed texture level's pack entry (Phase 28i). Compressed like the texture it belongs
/// to; identical levels anywhere in the pack are stored once ([`PackWriter::to_bytes`]).
fn level_entry((name, data): (String, Vec<u8>)) -> CookedEntry {
    CookedEntry {
        name,
        kind: CookKind::TextureLevel,
        source_size: 0,
        data,
        compress: true,
        meshlets: (0, 0),
        clusters: (0, 0),
    }
}

/// Builds a model's cluster DAG and returns its pack entries: the header, then a page each.
///
/// The build is cached under [`CookOptions::cache`] by the content hash of the model's own
/// bytes and the version of the format it would produce. Nothing else goes into the key,
/// because nothing else changes the answer: the builder is deterministic and reads the model
/// and nothing but the model. A cache file that will not decode is treated as a miss rather
/// than an error — a half-written one from an interrupted cook should cost a rebuild, not a
/// failed cook.
fn cook_virtual_geometry(
    context: &CookContext<'_>,
    name: &str,
    model: &ackee_asset::ModelData,
    source: &[u8],
) -> Result<Vec<CookedEntry>, String> {
    let asset = ackee_geometry::geometry_name(name);
    let key = format!(
        "{:016x}-v{}",
        ackee_vfs::content_hash(source),
        ackee_geometry::GEOMETRY_VERSION
    );
    if let Some(entries) = context
        .options
        .cache
        .as_deref()
        .and_then(|cache| cached_geometry(cache, &key, name, &asset))
    {
        return Ok(entries);
    }
    let Some(dag) = ackee_asset::virtual_geometry::build(model) else {
        return Err(format!(
            "`{name}` is cooked as virtual geometry but has no static triangles to cluster; a skinned model stays on the vertex path"
        ));
    };
    // The proxy: the same model at a detail everything that cannot walk a DAG can hold all of
    // — physics, the light bake, a ray's acceleration structure, the editor's picking, and a
    // GPU that cannot drive itself.
    let proxy = ackee_asset::virtual_geometry::proxy(model, &dag);
    let mut entries = vec![CookedEntry {
        name: asset.clone(),
        kind: CookKind::VirtualGeometry,
        source_size: 0,
        data: ackee_geometry::encode(&dag),
        compress: true,
        meshlets: (0, 0),
        clusters: (dag.clusters.len() as u32, dag.levels),
    }];
    for (index, page) in dag.pages.iter().enumerate() {
        entries.push(CookedEntry {
            name: ackee_geometry::page_name(&asset, index as u32),
            kind: CookKind::VirtualGeometryPage,
            source_size: 0,
            data: ackee_geometry::encode_page(page),
            compress: true,
            meshlets: (0, 0),
            clusters: (0, 0),
        });
    }
    entries.push(CookedEntry {
        name: ackee_geometry::proxy_name(name),
        kind: CookKind::VirtualProxy,
        source_size: 0,
        data: ackee_asset::cooked::encode_model(&proxy),
        compress: true,
        meshlets: (0, 0),
        clusters: (0, 0),
    });
    if let Some(cache) = context.options.cache.as_deref() {
        store_geometry(cache, &key, &entries);
    }
    Ok(entries)
}

/// A model's opacity micromaps (Phase 28h): every masked primitive's alpha test baked into a
/// side-car beside the model, `<model>.omm`, or nothing where the model has none.
///
/// Cached under [`CookOptions::cache`] by [`ackee_asset::micromap::bake_key`] — the hash of
/// everything the bake reads, the masked primitives' triangles, UVs, materials and texels at
/// the level the shader samples, with the bake's version and settings — so a cook that changed
/// none of those reads the side-car back rather than baking it again. A cache file that will
/// not decode is a miss.
fn cook_micromaps(
    context: &CookContext<'_>,
    name: &str,
    model: &ackee_asset::ModelData,
) -> Result<Option<CookedEntry>, String> {
    let settings = ackee_geometry::micromap::BakeSettings::default();
    if !(0..model.primitives.len())
        .any(|index| ackee_asset::micromap::is_masked_static(model, index))
    {
        return Ok(None);
    }
    let key = format!(
        "{:016x}-omm-v{}",
        ackee_asset::micromap::bake_key(model, &settings),
        ackee_geometry::micromap::BAKE_VERSION
    );
    let cached = context.options.cache.as_deref().and_then(|cache| {
        let bytes =
            std::fs::read(cache.join(format!("{key}{}", ackee_geometry::micromap::OMM_SUFFIX)))
                .ok()?;
        ackee_geometry::micromap::decode(&bytes).ok().map(|_| bytes)
    });
    let data = match cached {
        Some(bytes) => bytes,
        None => {
            // On the device the cook was asked for (Phase 57g): the GPU's micromaps are the
            // CPU's bytes, so the cache does not need to know which made them.
            let (file, _) = ackee_asset::micromap::bake_model_on(
                model,
                &settings,
                context.options.tool_device,
                context.options.verify_gpu,
            )
            .map_err(|e| format!("`{name}`: {e}"))?;
            let Some(file) = file else {
                return Ok(None);
            };
            let bytes = ackee_geometry::micromap::encode(&file);
            if let Some(cache) = context.options.cache.as_deref()
                && std::fs::create_dir_all(cache).is_ok()
            {
                let _ = std::fs::write(
                    cache.join(format!("{key}{}", ackee_geometry::micromap::OMM_SUFFIX)),
                    &bytes,
                );
            }
            bytes
        }
    };
    Ok(Some(CookedEntry {
        name: ackee_geometry::micromap::micromap_name(name),
        kind: CookKind::OpacityMicromap,
        source_size: 0,
        data,
        compress: true,
        meshlets: (0, 0),
        clusters: (0, 0),
    }))
}

/// The cached entries for a key, or `None` when there is no usable cache for it.
fn cached_geometry(cache: &Path, key: &str, model: &str, asset: &str) -> Option<Vec<CookedEntry>> {
    let header =
        std::fs::read(cache.join(format!("{key}{}", ackee_geometry::GEOMETRY_SUFFIX))).ok()?;
    let decoded = ackee_geometry::decode(&header).ok()?;
    let mut entries = vec![CookedEntry {
        name: asset.to_owned(),
        kind: CookKind::VirtualGeometry,
        source_size: 0,
        clusters: (decoded.clusters.len() as u32, decoded.levels),
        data: header,
        compress: true,
        meshlets: (0, 0),
    }];
    for (index, &words) in decoded.pages.iter().enumerate() {
        let page = std::fs::read(cache.join(ackee_geometry::page_name(
            &format!("{key}{}", ackee_geometry::GEOMETRY_SUFFIX),
            index as u32,
        )))
        .ok()?;
        // A page the header does not agree with means a cache written by another build; take
        // the miss.
        if page.len() != words as usize * 4 {
            return None;
        }
        entries.push(CookedEntry {
            name: ackee_geometry::page_name(asset, index as u32),
            kind: CookKind::VirtualGeometryPage,
            source_size: 0,
            data: page,
            compress: true,
            meshlets: (0, 0),
            clusters: (0, 0),
        });
    }
    entries.push(CookedEntry {
        name: ackee_geometry::proxy_name(model),
        kind: CookKind::VirtualProxy,
        source_size: 0,
        data: std::fs::read(cache.join(format!("{key}{}", ackee_geometry::PROXY_SUFFIX))).ok()?,
        compress: true,
        meshlets: (0, 0),
        clusters: (0, 0),
    });
    Some(entries)
}

/// Writes the entries into the cache under `key`. A cache that cannot be written is not an
/// error: the cook has the bytes and the next one will simply build again.
fn store_geometry(cache: &Path, key: &str, entries: &[CookedEntry]) {
    if std::fs::create_dir_all(cache).is_err() {
        return;
    }
    let asset = format!("{key}{}", ackee_geometry::GEOMETRY_SUFFIX);
    // The pages first and the header last, so a cache found with a header is a complete one.
    for entry in entries.iter().rev() {
        let file = match entry.kind {
            CookKind::VirtualGeometry => asset.clone(),
            CookKind::VirtualGeometryPage => {
                let page = entry
                    .name
                    .rsplit_once(".p")
                    .and_then(|(_, index)| index.parse::<u32>().ok())
                    .unwrap_or(0);
                ackee_geometry::page_name(&asset, page)
            }
            CookKind::VirtualProxy => format!("{key}{}", ackee_geometry::PROXY_SUFFIX),
            _ => continue,
        };
        let _ = std::fs::write(cache.join(file), &entry.data);
    }
}

/// Where a terrain the startup scene places stands, and how big it is.
struct TerrainPlacement {
    /// The manifest's pack name.
    name: String,
    origin: ackee_core::math::Vec3,
    world_size: f32,
    height_scale: f32,
}

/// Bakes each terrain's sky-exposure map and returns the cooked bytes by manifest pack name.
///
/// Also writes each map beside its manifest in the asset directory. That is a side effect of a
/// cook, and a deliberate one: a loose-file run has no pack to read the map out of, and a run
/// that thought the sky was open where the packaged run knew it was not would surface
/// differently and fail parity. The same reasoning put `ackee bake`'s `.probes` on disk.
///
/// Nothing here is fatal. A terrain that will not load, a scene that will not resolve and a
/// map that cannot be written are all reported where they belong -- the terrain's own cook
/// fails on a bad manifest -- and a missing map simply means open sky at run time.
fn sky_exposure_maps(
    options: &CookOptions,
    names: &[String],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    use ackee_bake::sky_exposure::{SkyExposureSettings, TerrainTarget, terrain_occluders};

    let root = &options.root;
    let Some(scene) = options.scene.as_deref() else {
        return Ok(Vec::new());
    };
    let Ok(scene) = std::fs::read_to_string(scene)
        .map_err(|e| e.to_string())
        .and_then(|text| SceneFile::parse(&text, scene).map_err(|e| e.to_string()))
        .and_then(|scene| scene.resolve_prefabs(root).map_err(|e| e.to_string()))
    else {
        return Ok(Vec::new());
    };
    let placements = terrain_placements(&scene.entities, root);
    if placements.is_empty() {
        return Ok(Vec::new());
    }
    let settings = SkyExposureSettings::default();
    // What the answer depends on, beside the terrain: the geometry that can shade it. The
    // model files' bytes rather than their triangles, so the key can be computed without
    // loading a single glTF and a cache hit costs nothing.
    let mut meshes: Vec<String> = scene
        .entities
        .iter()
        .flat_map(asset_references)
        .filter(|name| name.ends_with(".gltf") || name.ends_with(".glb"))
        .map(Cow::into_owned)
        .collect();
    meshes.sort();
    meshes.dedup();
    let mut scene_key = Vec::new();
    for mesh in &meshes {
        scene_key.extend_from_slice(mesh.as_bytes());
        let hash =
            std::fs::read(root.join(mesh)).map_or(0, |bytes| ackee_vfs::content_hash(&bytes));
        scene_key.extend_from_slice(&hash.to_le_bytes());
    }

    let mut triangles: Option<Vec<ackee_bake::bvh::Triangle>> = None;
    let mut out = Vec::new();
    for placement in placements {
        if !names.contains(&placement.name) {
            continue;
        }
        let Ok(asset) = ackee_terrain::TerrainAsset::load(&root.join(&placement.name)) else {
            continue;
        };
        let layout = ackee_terrain::TerrainLayout {
            tiles: asset.manifest.tiles,
            world_size: placement.world_size,
            height_scale: placement.height_scale,
        };
        let mut key = scene_key.clone();
        key.extend_from_slice(&asset.manifest.content_hash().to_le_bytes());
        for value in [
            placement.origin.x,
            placement.origin.y,
            placement.origin.z,
            placement.world_size,
            placement.height_scale,
            settings.cell_size,
            settings.max_distance,
            settings.eye_height,
            settings.puddle_margin,
            settings.puddle_slope_degrees,
        ] {
            key.extend_from_slice(&value.to_le_bytes());
        }
        for value in [settings.rays, settings.puddle_ring] {
            key.extend_from_slice(&value.to_le_bytes());
        }
        key.extend_from_slice(&settings.seed.to_le_bytes());
        let key = format!(
            "{:016x}-expo{}",
            ackee_vfs::content_hash(&key),
            ackee_asset::cooked::SKY_EXPOSURE_VERSION
        );
        let cached = options
            .cache
            .as_deref()
            .and_then(|cache| std::fs::read(cache.join(&key)).ok())
            .filter(|bytes| ackee_asset::cooked::decode_sky_exposure(bytes).is_ok());
        let data = match cached {
            Some(bytes) => bytes,
            None => {
                // The scene's meshes are loaded once, and only when something actually misses.
                let scene_triangles = triangles.get_or_insert_with(|| {
                    ackee_bake::scene::gather_triangles(&scene, root).unwrap_or_else(|error| {
                        ackee_core::log::warn!(
                            %error,
                            "the sky-exposure bake cannot read the scene's meshes; \
                             baking against the terrain alone"
                        );
                        Vec::new()
                    })
                });
                let target = TerrainTarget {
                    origin: placement.origin,
                    layout,
                    source: &asset,
                };
                let mut occluders = scene_triangles.clone();
                terrain_occluders(&target, &mut occluders);
                // On the device the cook was asked for (Phase 57d): the GPU's map is the CPU's
                // bytes, so the cache does not need to know which made it.
                let (map, _) = ackee_bake::sky_exposure_gpu::bake_over_on(
                    &ackee_bake::bvh::Bvh::new(occluders),
                    &target,
                    &settings,
                    options.tool_device,
                    options.verify_gpu,
                )
                .map_err(|e| format!("`{}`: {e}", placement.name))?;
                let bytes = ackee_asset::cooked::encode_sky_exposure(&map);
                if let Some(cache) = options.cache.as_deref()
                    && std::fs::create_dir_all(cache).is_ok()
                {
                    let _ = std::fs::write(cache.join(&key), &bytes);
                }
                bytes
            }
        };
        let file = ackee_asset::cooked::sky_exposure_name(&placement.name);
        if let Err(error) = std::fs::write(root.join(&file), &data) {
            ackee_core::log::warn!(%error, file, "cannot write a terrain's sky-exposure map");
        }
        out.push((placement.name, data));
    }
    Ok(out)
}

/// The pack name of a scene's navigation: `main_street.ron` gives `main_street.nav`.
pub fn navigation_name(scene: &str) -> String {
    match scene.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.nav"),
        None => format!("{scene}.nav"),
    }
}

/// Bakes the navigation of every scene in the asset set that has a `navigation` section.
///
/// Each scene is spawned into a world of its own and its input collected there -- the same
/// function the player runs when it loads the scene -- so the file's input hash is the one the
/// player will compute, and a loose run and a packaged one navigate the same mesh. Baked files
/// are cached by that hash and, like the sky-exposure maps, also written beside the scene on
/// disk. A scene that will not spawn is left to its own cook to report.
/// The world partitions of the scenes that have a `world_partition` section (Phase 77), by the
/// scene's pack name: built from the source files, never from a partition on the disk.
fn far_field_partitions(
    options: &CookOptions,
    names: &[String],
) -> Result<Vec<(String, crate::far_field_build::BuiltPartition)>, String> {
    let root = &options.root;
    let scenes: Vec<String> = names
        .iter()
        .filter(|name| name.ends_with(".ron") && !name.starts_with("prefabs/"))
        .filter(|name| {
            std::fs::read_to_string(root.join(name))
                .is_ok_and(|text| text.contains("world_partition"))
        })
        .cloned()
        .collect();
    let built = ackee_core::tasks::par_map(scenes, |name| {
        crate::far_field_build::build_partition(root, &name)
            .map(|built| built.map(|b| (name.clone(), b)))
            .map_err(|e| format!("`{name}`'s world partition: {e}"))
    });
    let mut out = Vec::new();
    for result in built {
        if let Some(entry) = result? {
            out.push(entry);
        }
    }
    Ok(out)
}

/// A model the cook made itself (an HLOD proxy, Phase 77b): cooked as a model file is, its
/// textures compressed as the options say.
fn cook_generated_model(
    context: &CookContext<'_>,
    name: &str,
    bytes: &[u8],
) -> Result<CookedEntry, String> {
    let mut model =
        ackee_asset::load_gltf_slice(name, bytes).map_err(|e| format!("`{name}`: {e}"))?;
    ackee_asset::cooked::cook_model_textures_on(
        &mut model,
        context.options.texture_target(),
        context.options.tool_device,
        context.options.verify_gpu,
    )
    .map_err(|e| format!("`{name}`: {e}"))?;
    Ok(CookedEntry {
        name: name.to_owned(),
        kind: CookKind::Model,
        source_size: bytes.len() as u64,
        data: ackee_asset::cooked::encode_model(&model),
        compress: true,
        meshlets: (0, 0),
        clusters: (0, 0),
    })
}

fn navigation_maps(
    options: &CookOptions,
    names: &[String],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let root = &options.root;
    let scenes: Vec<(String, SceneFile)> = names
        .iter()
        .filter(|name| name.ends_with(".ron") && !name.starts_with("prefabs/"))
        .filter_map(|name| {
            let text = std::fs::read_to_string(root.join(name)).ok()?;
            if !text.contains("navigation") {
                return None;
            }
            let scene = SceneFile::parse(&text, &root.join(name)).ok()?;
            scene
                .environment
                .navigation
                .is_some()
                .then(|| (name.clone(), scene))
        })
        .collect();
    let baked = ackee_core::tasks::par_map(scenes, |(name, scene)| {
        let desc = scene.environment.navigation.clone()?;
        let mut world = ackee_ecs::World::new();
        world.insert_resource(crate::navigation::DeferNavigation);
        // Every cell's content, not only what streams in at the start (Phase 77c).
        world.insert_resource(crate::world_grid::SpawnWhole);
        if let Err(error) = crate::game::spawn_scene(&mut world, &scene, root) {
            ackee_core::log::warn!(%error, scene = %name, "cannot spawn a scene to bake its navigation");
            return None;
        }
        let input = crate::navigation::collect_input(&mut world, &desc);
        let settings = crate::navigation::bake_settings(&desc, &input);
        let agents = crate::navigation::agent_types(&desc);
        let key = format!(
            "{:016x}-nav{}",
            ackee_nav::input_hash(&input, &settings, &agents),
            ackee_nav::FORMAT_VERSION
        );
        let cached = options
            .cache
            .as_deref()
            .and_then(|cache| std::fs::read(cache.join(&key)).ok())
            .filter(|bytes| ackee_nav::format::read(bytes).is_ok());
        let bytes = match cached {
            Some(bytes) => bytes,
            None => {
                // On the device the cook was asked for (Phase 57e): the GPU's rasterization gives
                // the CPU's bytes, and `auto` keeps the CPU.
                let data = match ackee_nav::gpu::bake_on(
                    &input,
                    &settings,
                    &agents,
                    options.tool_device,
                    options.verify_gpu,
                ) {
                    Ok((data, _)) => data,
                    Err(error) => return Some(Err(format!("`{name}`: {error}"))),
                };
                let bytes = ackee_nav::format::write(&data);
                if let Some(cache) = options.cache.as_deref()
                    && std::fs::create_dir_all(cache).is_ok()
                {
                    let _ = std::fs::write(cache.join(&key), &bytes);
                }
                bytes
            }
        };
        let file = navigation_name(&name);
        if let Err(error) = std::fs::write(root.join(&file), &bytes) {
            ackee_core::log::warn!(%error, file, "cannot write a scene's navigation");
        }
        Some(Ok((name, bytes)))
    });
    baked.into_iter().flatten().collect()
}

/// Builds the tiles of every terrain made from a layer stack whose tiles are not on disk yet
/// (Phase 51j: a sample commits its generator graph, not its tiles), held to the hashes its
/// manifest records. The size and height come from where the startup scene places it, or else
/// from the stack's generator graph.
fn build_stacked_terrains(options: &CookOptions) -> Result<(), String> {
    let root = &options.root;
    let placements: Vec<TerrainPlacement> = options
        .scene
        .as_deref()
        .and_then(|scene| {
            std::fs::read_to_string(scene)
                .ok()
                .map(|text| (scene, text))
        })
        .and_then(|(scene, text)| SceneFile::parse(&text, scene).ok())
        .and_then(|scene| scene.resolve_prefabs(root).ok())
        .map(|scene| terrain_placements(&scene.entities, root))
        .unwrap_or_default();
    let mut manifests = Vec::new();
    let mut pending = vec![root.clone()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .to_string_lossy()
                .ends_with(ackee_terrain::MANIFEST_SUFFIX)
            {
                manifests.push(path);
            }
        }
    }
    manifests.sort();
    for path in manifests {
        let Ok(manifest) = ackee_terrain::TerrainManifest::load(&path) else {
            continue; // Reported where the manifest itself is cooked.
        };
        if manifest.stack.is_empty() {
            continue;
        }
        let name = pack_name(root, &path)?;
        let dimensions = placements
            .iter()
            .find(|p| p.name == name)
            .map(|p| (p.world_size, p.height_scale))
            .or_else(|| ackee_terragen::build::dimensions_from_stack(&path, &manifest))
            .ok_or_else(|| {
                format!(
                    "`{name}` is built from a stack, but no scene places it and it has no generator graph to give its size"
                )
            })?;
        ackee_terragen::build::build_tiles(
            &path,
            dimensions.0,
            dimensions.1,
            ackee_terragen::build::Hashes::Check,
        )
        .map_err(|e| format!("`{name}`: {e}"))?;
    }
    Ok(())
}

/// Every terrain in a resolved scene, with its world position.
fn terrain_placements(entities: &[EntityDesc], root: &Path) -> Vec<TerrainPlacement> {
    fn walk(
        entity: &EntityDesc,
        parent: &ackee_scene::Transform,
        root: &Path,
        out: &mut Vec<TerrainPlacement>,
    ) {
        let transform = parent.mul_transform(&entity.transform.to_transform());
        if let Some(terrain) = &entity.terrain
            && let Ok(name) = pack_name(root, Path::new(&terrain.asset))
        {
            out.push(TerrainPlacement {
                name,
                origin: transform.translation,
                world_size: terrain.world_size,
                height_scale: terrain.height_scale,
            });
        }
        for child in &entity.children {
            walk(child, &transform, root, out);
        }
    }
    let mut out = Vec::new();
    for entity in entities {
        walk(entity, &ackee_scene::Transform::default(), root, &mut out);
    }
    out
}

/// The startup scene's and the prefabs' entities, with prefabs resolved. Files that don't parse
/// are skipped here; the cook reports them.
fn referenced_entities(options: &CookOptions, names: &[String]) -> Vec<EntityDesc> {
    let root = &options.root;
    let mut entities = Vec::new();
    if let Some(scene) = &options.scene
        && let Ok(text) = std::fs::read_to_string(scene)
        && let Ok(scene) = SceneFile::parse(&text, scene).and_then(|s| s.resolve_prefabs(root))
    {
        entities.extend(scene.entities);
    }
    for prefab in names
        .iter()
        .filter(|name| name.starts_with("prefabs/") && name.ends_with(".ron"))
    {
        let probe = SceneFile {
            entities: vec![EntityDesc {
                prefab: Some(prefab.clone()),
                ..Default::default()
            }],
            ..Default::default()
        };
        if let Ok(resolved) = probe.resolve_prefabs(root) {
            entities.extend(resolved.entities);
        }
    }
    entities
}

/// The models `ConvexHull` colliders use, by pack name.
fn hull_models(entities: &[EntityDesc], root: &Path) -> HashSet<String> {
    let mut models = HashSet::new();
    for entity in entities {
        entity.visit(&mut |e| {
            if let Some(ShapeDesc::ConvexHull { mesh }) = e.collider.as_ref().map(|c| &c.shape)
                && let Ok(name) = pack_name(root, Path::new(mesh))
            {
                models.insert(name);
            }
        });
    }
    models
}

/// The models cooked as virtual geometry, by pack name: every model a `<model>.model.ron`
/// marks, and every model a scene or prefab names with [`MeshDesc::Virtual`].
///
/// A settings file is the authoritative way to say it, because it says it once for every
/// reference there is; naming the model `Virtual` in a scene is the quick way, for one entity.
/// Either is enough — a model of millions of triangles must never end up on the vertex path
/// because one scene forgot.
fn virtual_models(
    entities: &[EntityDesc],
    names: &[String],
    root: &Path,
) -> Result<HashSet<String>, String> {
    let mut models = HashSet::new();
    for name in names
        .iter()
        .filter(|name| name.ends_with(ackee_scene::format::MODEL_SETTINGS_SUFFIX))
    {
        let path = root.join(name);
        // Read from the path rather than through `ModelSettings::load_for`: the cook works on
        // a directory it has not mounted, so there is no VFS to look the model up in.
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("cannot read `{name}`: {e}"))?;
        let settings = ModelSettings::parse(&text, &path).map_err(|e| e.to_string())?;
        let model = name
            .strip_suffix(ackee_scene::format::MODEL_SETTINGS_SUFFIX)
            .expect("filtered above")
            .to_owned();
        if !names.contains(&model) {
            return Err(format!(
                "`{name}` has no model: `{model}` is not in the asset directory"
            ));
        }
        if settings.virtual_geometry {
            models.insert(model);
        }
    }
    for entity in entities {
        entity.visit(&mut |e| {
            if let Some(MeshDesc::Virtual(path)) = e.mesh.as_ref()
                && let Ok(name) = pack_name(root, Path::new(path))
            {
                models.insert(name);
            }
        });
    }
    Ok(models)
}

/// How the entities use each texture file, by pack name.
fn texture_usages(
    entities: &[EntityDesc],
    names: &[String],
    root: &Path,
) -> HashMap<String, TextureUsage> {
    let mut usages: HashMap<String, TextureUsage> = HashMap::new();
    let mut add = |file: Option<&str>, usage: TextureUsage| {
        if let Some(name) = file.and_then(|file| pack_name(root, Path::new(file)).ok()) {
            let entry = usages.entry(name).or_default();
            *entry = entry.merge(usage);
        }
    };
    let usage = |color, normal, data, sprite| TextureUsage {
        color,
        normal,
        data,
        sprite,
        mask: false,
    };
    let (color, normal, data, sprite) = (
        usage(true, false, false, false),
        usage(false, true, false, false),
        usage(false, false, true, false),
        usage(false, false, false, true),
    );
    // A slot that reads red alone (Phase 75a): `data` to every encoding but `Small`'s.
    let mask = TextureUsage {
        mask: true,
        ..Default::default()
    };
    // Every material file, whether or not a scene names it (gameplay code may spawn prefabs
    // that do), and the inline materials.
    let mut materials: Vec<MaterialDesc> = names
        .iter()
        .filter(|name| name.ends_with(".material.ron"))
        .filter_map(|name| MaterialDesc::load(&root.join(name)).ok())
        .collect();
    let mut sprites = Vec::new();
    for entity in entities {
        entity.visit(&mut |e| {
            materials.extend(e.material.clone().filter(|m| m.asset.is_none()));
            sprites.extend(e.sprite.as_ref().and_then(|s| s.texture.clone()));
            sprites.extend(e.particles.as_ref().and_then(|p| p.texture.clone()));
        });
    }
    for material in &materials {
        let [
            base_color,
            normal_map,
            metallic_roughness,
            occlusion,
            emissive,
            height,
            detail_normal,
            region,
            micro,
            wrinkle,
        ] = material.texture_files();
        add(base_color, color);
        add(emissive, color);
        add(normal_map, normal);
        add(detail_normal, normal);
        add(metallic_roughness, data);
        // Skin keeps its cavity in the occlusion map's green.
        let skin = material.template == ackee_scene::format::MaterialTemplate::Skin;
        add(occlusion, if skin { data } else { mask });
        add(height, mask);
        // A face's three slots carry different things per template, and the encoding follows
        // what is in them rather than which slot they are in: skin's region mask is data,
        // the eye's iris in the same slot is a picture of an eye; skin's pores are a normal
        // map, the eye's veins in the same slot are a mask. The wrinkle atlas is data
        // whatever else it is, because two of its channels are a normal and the third is a
        // region, and a two-channel normal encoding would throw the region away.
        let eye = material.template == ackee_scene::format::MaterialTemplate::Eye;
        add(region, if eye { color } else { data });
        add(micro, if eye { data } else { normal });
        add(wrinkle, data);
    }
    for file in &sprites {
        add(Some(file), sprite);
    }
    // Terrain layer textures, from every terrain manifest.
    for name in names
        .iter()
        .filter(|name| name.ends_with(ackee_terrain::MANIFEST_SUFFIX))
    {
        if let Ok(manifest) = ackee_terrain::TerrainManifest::load(&root.join(name)) {
            for layer in &manifest.layers {
                let [albedo_file, normal_file, orm_file] = layer.texture_files();
                add(albedo_file, color);
                add(normal_file, normal);
                add(orm_file, data);
            }
            add(manifest.ground_map.as_deref(), data);
        }
    }
    usages
}

/// A terrain's layer textures of one kind share a texture array, so each must be the array's
/// size or a power-of-two multiple of it.
fn check_terrain_texture_sizes(
    root: &Path,
    name: &str,
    manifest: &ackee_terrain::TerrainManifest,
) -> Result<(), String> {
    use ackee_terrain::material::{array_size, mip_offset};
    for (index, kind) in ackee_terrain::TextureKind::ALL.into_iter().enumerate() {
        let mut textures = Vec::new();
        for layer in &manifest.layers {
            if let Some(file) = layer.texture_files()[index] {
                let texture = ackee_asset::load_texture(root.join(file))
                    .map_err(|e| format!("`{name}`: {e}"))?;
                textures.push((&layer.name, file, (texture.width(), texture.height())));
            }
        }
        let sizes: Vec<(u32, u32)> = textures.iter().map(|(_, _, size)| *size).collect();
        let Some((width, height)) = array_size(&sizes) else {
            continue;
        };
        for (layer, file, size) in textures {
            if mip_offset(size, (width, height)).is_none() {
                let kind = kind.label();
                return Err(format!(
                    "`{name}`: layer `{layer}`'s {kind} texture `{file}` is {} × {}, but the terrain's {kind} textures are {width} × {height}; layer textures of one kind must be that size or a power-of-two multiple of it",
                    size.0, size.1
                ));
            }
        }
    }
    Ok(())
}

/// Files an entity loads: its glTF mesh, its character, its material file or its material's
/// texture maps, its sprite and particle textures, its baked light probes, and its collider's
/// physics material and mesh.
///
/// A character's own list (the model, the levels of detail, the clip libraries, the materials
/// and the rest) is checked where the character file itself is cooked; what the entity pulls
/// in is the character file, which then has to exist.
///
/// Mostly borrowed from the entity; a probe volume baked by the hour is the one reference that
/// is spelled rather than stored, which is what the `Cow` is for.
fn asset_references(entity: &EntityDesc) -> Vec<Cow<'_, str>> {
    let mesh = entity.mesh.as_ref().and_then(MeshDesc::model);
    let character = entity.character.as_ref().map(|c| c.asset.as_str());
    let material = entity.material.as_ref().map_or([None; 13], |m| {
        let maps = m.texture_files();
        let [profile, skin_profile] = m.diffusion_files();
        std::array::from_fn(|slot| match slot {
            0 => m.asset.as_deref(),
            // The material's diffusion profile, and skin's override of it. A scene that names
            // one and ships without it is a surface that stopped scattering, which says
            // nothing at all at run time.
            11 => profile,
            12 => skin_profile,
            other => maps[other - 1],
        })
    });
    let textures = [
        entity.sprite.as_ref().and_then(|s| s.texture.as_deref()),
        entity.particles.as_ref().and_then(|p| p.texture.as_deref()),
        entity.collider.as_ref().and_then(|c| c.material.as_deref()),
        entity.collider.as_ref().and_then(|c| c.shape.mesh()),
        entity.ragdoll.as_ref().and_then(|r| r.asset.as_deref()),
        entity.terrain.as_ref().map(|t| t.asset.as_str()),
        // The spot light's `.ies` photometric profile. A scene that names one and ships
        // without it is a light with the wrong shape, which says nothing at runtime.
        entity
            .spot_light
            .as_ref()
            .and_then(|l| l.profile.as_deref()),
        // A groom a scene puts on an entity of its own: a wig, a mane. A character's grooms
        // are references of the character file and are checked where that is cooked.
        entity.hair.as_ref().map(|hair| hair.groom.as_str()),
    ];
    // The baked light probes: one file, or one per hour of the day for a volume with
    // keyframes, in which case the `file` the scene names is never written and must not be
    // asked for.
    let probes = entity.light_probes.as_ref().map_or(Vec::new(), |probes| {
        let hours = probes.keyframe_hours();
        if hours.is_empty() {
            vec![Cow::Borrowed(probes.file.as_str())]
        } else {
            hours
                .into_iter()
                .map(|hour| Cow::Owned(probes.keyframe_file(hour)))
                .collect()
        }
    });
    // What an emitter names beyond its texture (Phase 41): its sub-emitters' files, its
    // particles' mesh, and its trails' texture; and an entity trail's texture. A sub-emitter's
    // own references are read from its file at run time.
    let particles = entity.particles.as_ref().map_or(Vec::new(), |p| {
        p.sub_emitters
            .iter()
            .map(|sub| Some(sub.particles.as_str()))
            .chain([
                p.mesh.as_ref().and_then(|m| m.mesh.model()),
                p.trail.as_ref().and_then(|t| t.texture.as_deref()),
            ])
            .collect()
    });
    let trail = entity.trail.as_ref().and_then(|t| t.texture.as_deref());
    std::iter::once(mesh)
        .chain(std::iter::once(character))
        .chain(material)
        .chain(textures)
        .chain(particles)
        .chain(std::iter::once(trail))
        .flatten()
        .map(Cow::Borrowed)
        .chain(probes)
        .collect()
}

/// Checks the materials a scene or prefab writes inline.
///
/// A material *file* is checked where it is cooked, but an inline one is only ever part of an
/// entity, and the mistakes a face template invites -- a `skin` block on a `Lit` material, a
/// wrinkle drive naming a fourth map -- are all silent at run time. Better here than never.
fn check_inline_materials(file: &str, entities: &[EntityDesc]) -> Result<(), String> {
    let mut failure = None;
    for entity in entities {
        entity.visit(&mut |e| {
            if let (Some(material), None) = (&e.material, &failure)
                && let Err(message) = material.validate()
            {
                let named = e.name.as_deref().unwrap_or("an entity");
                failure = Some(format!("`{file}`: `{named}`'s material: {message}"));
            }
        });
    }
    match failure {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

/// Cooks into a pack file.
/// [`cook`] straight into the pack at `out`, each batch's entries written as they are done, so
/// the cook holds a batch of files rather than the whole pack (ADR 0161).
pub fn cook_to_file(options: &CookOptions, out: &Path) -> Result<CookReport, String> {
    let write_error = |e: std::io::Error| format!("cannot write `{}`: {e}", out.display());
    let mut pack = ackee_vfs::PackFileWriter::create(out).map_err(write_error)?;
    match cook_into(options, &mut pack) {
        Ok(report) => {
            pack.finish().map_err(write_error)?;
            Ok(report)
        }
        Err(error) => {
            pack.abandon();
            Err(error)
        }
    }
}

/// File types that go into a pack; anything else is skipped. `stream` is the empty side-car
/// that marks a sound to stream (Phase 39b): without it a packaged game would decode the sound
/// whole.
// `wgsl` is a game post effect's shader (Phase 63c), which the `*.post.ron` names and the game
// reads at run time, so it goes in as it is.
const PACKED_EXTENSIONS: &[&str] = &[
    "gltf", "glb", "png", "jpg", "jpeg", "exr", "tga", "tif", "tiff", "webp", "dds", "hdr", "cube",
    "probes", "tile", "wav", "ogg", "flac", "mp3", "stream", "ttf", "otf", "ron", "txt", "json",
    "toml", "csv", "ies", "ackhair", "biome", "wgsl",
];

fn collect(
    root: &Path,
    dir: &Path,
    files: &mut Vec<(String, PathBuf)>,
    skipped: &mut Vec<(String, &'static str)>,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let name = relative_name(root, &path);
        if file_name.starts_with('.') {
            skipped.push((name, "hidden"));
        } else if file_name.ends_with(ackee_assetdb::meta::META_SUFFIX) {
            // An asset's id, tags and licence (Phase 73a): the tools' business, never a game's.
            skipped.push((name, "asset metadata stays on disk"));
        } else if file_name.ends_with(ackee_assetdb::meta::REDIRECT_SUFFIX) {
            skipped.push((
                name,
                "redirects stay on disk until `ackee assets fix-redirects`",
            ));
        } else if file_name.ends_with(ackee_scene::character::RECIPE_SUFFIX) {
            // A recipe is what a character was made from, not part of one: the editor reopens
            // it and a shipped game never reads it, so it stays on disk beside the saves.
            skipped.push((name, "character recipes are authoring files"));
        } else if file_name.ends_with(ackee_graph::GRAPH_EXTENSION) {
            // `*.animgraph.ron` deliberately does not match: a component graph is code and
            // ships beside the pack as a module, an animation graph is one of a character's
            // assets and belongs in it.
            skipped.push((name, "graphs ship as modules beside the pack"));
        } else if ackee_scene::far_field::is_partition_output(&name) {
            // A partition the world editor wrote beside its scene (Phase 77): the cook builds
            // its own from the scene, so the pack always holds the scene's.
            skipped.push((name, "partitions are built by the cook from their scenes"));
        } else if entry.file_type()?.is_dir() {
            if dir == root && file_name == "saves" {
                skipped.push((name, "save games stay on disk"));
            } else {
                collect(root, &path, files, skipped)?;
            }
        } else {
            let extension = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if PACKED_EXTENSIONS.contains(&extension.as_str()) {
                files.push((name, path));
            } else if extension == ackee_asset::cooked::SKY_EXPOSURE_EXTENSION {
                skipped.push((name, "sky exposure is baked by the cook"));
            } else if extension == "nav" {
                skipped.push((name, "navigation is baked by the cook"));
            } else if extension == "delta" {
                skipped.push((
                    name,
                    "terrain layer deltas are authoring files; the tiles hold what they make",
                ));
            } else if extension == "bin" {
                skipped.push((name, "glTF buffers are part of the cooked models"));
            } else {
                skipped.push((name, "unknown file type"));
            }
        }
    }
    Ok(())
}

/// Takes out of `files` every file a model's settings name as the source it was imported from
/// (`import.source` in a `<model>.model.ron` among them).
///
/// A source is what a model was made from, not part of the game, as a character's recipe is:
/// the model the import wrote is cooked and the source never is. Most sources would be left
/// out anyway as a type the cook does not know, an FBX or an OBJ, but a glTF compressed with an
/// extension only the importer decodes is a `.glb` like any other, and cooking it fails -- so a
/// project that keeps its sources beside its assets, as the import pipeline allows, could not
/// be packaged without this.
fn skip_import_sources(
    files: &mut Vec<(String, PathBuf)>,
    skipped: &mut Vec<(String, &'static str)>,
) {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let sources: HashSet<PathBuf> = files
        .iter()
        .filter(|(name, _)| name.ends_with(ackee_scene::format::MODEL_SETTINGS_SUFFIX))
        .filter_map(|(_, path)| {
            let text = std::fs::read_to_string(path).ok()?;
            let source = ModelSettings::parse(&text, path).ok()?.import?.source;
            let source = Path::new(&source);
            // Relative to the model's own directory, as the importer writes it.
            let full = match source.is_absolute() {
                true => source.to_owned(),
                false => path.parent()?.join(source),
            };
            Some(canonical(&full))
        })
        .collect();
    if sources.is_empty() {
        return;
    }
    files.retain(|(name, path)| {
        let source = sources.contains(&canonical(path));
        if source {
            skipped.push((
                name.clone(),
                "import sources are what a model was made from",
            ));
        }
        !source
    });
}

fn relative_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// The pack name of a file that must lie inside the asset root.
fn pack_name(root: &Path, path: &Path) -> Result<String, String> {
    let path = if path.is_absolute() {
        ackee_vfs::lexical_normalize(path)
    } else {
        ackee_vfs::lexical_normalize(&root.join(path))
    };
    let root = ackee_vfs::lexical_normalize(root);
    match path.strip_prefix(&root) {
        Ok(relative) if !relative.as_os_str().is_empty() => {
            Ok(relative_name(Path::new(""), relative))
        }
        _ => Err(format!(
            "`{}` must be inside the asset directory `{}`",
            path.display(),
            root.display()
        )),
    }
}

fn utf8<'a>(name: &str, bytes: &'a [u8]) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|_| format!("`{name}` is not UTF-8 text"))
}

/// The asset paths a table's `Asset` columns name.
fn table_assets(table: &ackee_gameplay::tables::DataTable) -> Vec<Cow<'_, str>> {
    use ackee_gameplay::tables::{Cell, ColumnType};
    let columns: Vec<usize> = table
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.ty == ColumnType::Asset)
        .map(|(i, _)| i)
        .collect();
    table
        .rows
        .iter()
        .flat_map(|(_, cells)| columns.iter().filter_map(move |&i| cells.get(i)))
        .filter_map(|cell| match cell {
            Cell::Text(path) if !path.is_empty() => Some(Cow::Borrowed(path.as_str())),
            _ => None,
        })
        .collect()
}

/// A packed atlas page: its pack name and its PNG bytes.
type AtlasPage = (String, Vec<u8>);

/// The sprite atlases of an asset set: each atlas file's pages as PNG bytes, by pack name,
/// and the index of where every packed image went.
#[derive(Debug, Default)]
struct SpriteAtlases {
    /// Each atlas file's pages: (atlas, [(page, PNG bytes)]).
    pages: Vec<(String, Vec<AtlasPage>)>,
    index: ackee_2d::atlas::AtlasIndex,
}

/// Packs every `*.atlas.ron` of the asset set. An image is packed once: the first atlas (by
/// name) to ask for it has it, and a later one that asks again is an error, since a sprite
/// can be drawn from one page only. Images drawn other than as sprites stay loose (see
/// [`loose_images`]).
fn sprite_atlases(
    root: &Path,
    names: &[String],
    entities: &[EntityDesc],
) -> Result<SpriteAtlases, String> {
    use ackee_2d::atlas::{AtlasDesc, AtlasSource, SpriteImage};
    let mut out = SpriteAtlases::default();
    let loose = loose_images(root, entities);
    for atlas in names
        .iter()
        .filter(|n| n.ends_with(ackee_2d::atlas::ATLAS_SUFFIX))
    {
        let text = std::fs::read_to_string(root.join(atlas))
            .map_err(|e| format!("cannot read `{atlas}`: {e}"))?;
        let desc = AtlasDesc::parse(&text).map_err(|e| format!("`{atlas}`: {e}"))?;
        let mut images: Vec<String> = match &desc.source {
            AtlasSource::Folder { recursive } => {
                let folder = atlas.rsplit_once('/').map_or("", |(dir, _)| dir);
                let prefix = if folder.is_empty() {
                    String::new()
                } else {
                    format!("{folder}/")
                };
                names
                    .iter()
                    .filter(|n| {
                        n.to_ascii_lowercase().ends_with(".png")
                            && n.starts_with(&prefix)
                            && (*recursive || !n[prefix.len()..].contains('/'))
                    })
                    .cloned()
                    .collect()
            }
            AtlasSource::Scene(scene) => scene_sprite_images(root, scene)
                .map_err(|e| format!("`{atlas}`: {e}"))?
                .into_iter()
                .filter(|image| names.contains(image))
                .collect(),
        };
        images.retain(|image| !desc.exclude.contains(image) && !loose.contains(image));
        images.sort();
        images.dedup();
        if let Some(twice) = images.iter().find(|i| out.index.sprites.contains_key(*i)) {
            return Err(format!(
                "`{atlas}` packs `{twice}`, which another atlas already packs"
            ));
        }
        let mut sprites = Vec::with_capacity(images.len());
        for image in &images {
            let data = ackee_asset::load_image(root.join(image))
                .map_err(|e| format!("`{atlas}` cannot read `{image}`: {e}"))?;
            sprites.push(SpriteImage {
                name: image.clone(),
                width: data.width,
                height: data.height,
                rgba8: data.rgba8,
            });
        }
        if sprites.is_empty() {
            out.pages.push((atlas.clone(), Vec::new()));
            continue;
        }
        let packed = ackee_2d::atlas::pack(&sprites, desc.settings())
            .map_err(|e| format!("`{atlas}`: {e}"))?;
        let mut pages = Vec::with_capacity(packed.pages.len());
        for (page, ([width, height], rgba8)) in packed.pages.iter().enumerate() {
            let image = ackee_asset::ImageData {
                width: *width,
                height: *height,
                rgba8: rgba8.clone(),
            };
            let bytes = image
                .encode_png()
                .map_err(|e| format!("`{atlas}`: page {page}: {e}"))?;
            pages.push((ackee_2d::atlas::page_name(atlas, page as u32), bytes));
        }
        out.index.add(atlas, &packed);
        out.pages.push((atlas.clone(), pages));
    }
    Ok(out)
}

/// The images an atlas leaves loose, by pack name: particles' and trails' (which do not draw
/// from atlases), and the images of the sprites and tile sets that have normal maps with the
/// normal maps (Phase 58c: the two images share one set of UVs).
fn loose_images(root: &Path, entities: &[EntityDesc]) -> HashSet<String> {
    let mut images = HashSet::new();
    let mut add = |path: &Path| {
        if let Ok(name) = pack_name(root, path) {
            images.insert(name);
        }
    };
    for entity in entities {
        entity.visit(&mut |e| {
            for texture in [
                e.particles.as_ref().and_then(|p| p.texture.as_ref()),
                e.trail.as_ref().and_then(|t| t.texture.as_ref()),
            ]
            .into_iter()
            .flatten()
            {
                add(Path::new(texture));
            }
            if let Some(sprite) = &e.sprite
                && let Some(normal) = &sprite.normal_map
            {
                add(Path::new(normal));
                if let Some(texture) = &sprite.texture {
                    add(Path::new(texture));
                }
            }
            if let Some(map) = &e.tilemap
                && let Ok(text) = std::fs::read_to_string(root.join(&map.tileset))
                && let Ok(set) = ackee_2d::tileset::TileSet::parse(&text)
                && let Some(normal) = &set.normal_sheet
            {
                let dir = Path::new(&map.tileset).parent().unwrap_or(Path::new(""));
                add(&dir.join(&set.sheet));
                add(&dir.join(normal));
            }
        });
    }
    images
}

/// The images a scene draws as sprites, by pack name: its and its prefabs' sprites, its
/// tilemaps' sheets and its 2D skeletons' slot images.
fn scene_sprite_images(root: &Path, scene: &str) -> Result<Vec<String>, String> {
    let path = root.join(scene);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read `{scene}`: {e}"))?;
    let file = SceneFile::parse(&text, &path)
        .and_then(|s| s.resolve_prefabs(root))
        .map_err(|e| format!("`{scene}`: {e}"))?;
    let mut images = Vec::new();
    let mut add = |path: &Path| {
        if let Ok(name) = pack_name(root, path) {
            images.push(name);
        }
    };
    for entity in &file.entities {
        entity.visit(&mut |e| {
            if let Some(texture) = e.sprite.as_ref().and_then(|s| s.texture.as_ref()) {
                add(Path::new(texture));
            }
            if let Some(map) = &e.tilemap
                && let Ok(text) = std::fs::read_to_string(root.join(&map.tileset))
                && let Ok(set) = ackee_2d::tileset::TileSet::parse(&text)
            {
                let dir = Path::new(&map.tileset).parent().unwrap_or(Path::new(""));
                add(&dir.join(&set.sheet));
            }
            if let Some(skeleton) = &e.skeleton_2d
                && let Ok(json) = std::fs::read_to_string(root.join(&skeleton.file))
                && let Ok(parsed) = ackee_2d::skeleton::Skeleton::from_dragonbones(&json)
            {
                for image in parsed.slots.iter().filter_map(|s| s.image.as_ref()) {
                    add(&Path::new(&skeleton.images).join(format!("{image}.png")));
                }
            }
        });
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source kept beside the assets is left out of the pack and the model made from it is
    /// not, whatever the source's type -- the compressed glTF the import gallery keeps would
    /// otherwise fail the cook.
    #[test]
    fn the_files_models_were_imported_from_are_left_out() {
        let root = std::env::temp_dir().join(format!("ackee-cook-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("models")).unwrap();
        std::fs::create_dir_all(root.join("source")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        write("source/vase.glb", "compressed");
        write("source/loose.glb", "not anybody's source");
        write("models/vase.glb", "decoded");
        write(
            "models/vase.glb.model.ron",
            "(import: Some((source: \"../source/vase.glb\")))",
        );
        let mut files: Vec<(String, PathBuf)> = [
            "models/vase.glb",
            "models/vase.glb.model.ron",
            "source/loose.glb",
            "source/vase.glb",
        ]
        .iter()
        .map(|name| (name.to_string(), root.join(name)))
        .collect();
        let mut skipped = Vec::new();
        skip_import_sources(&mut files, &mut skipped);
        let kept: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            kept,
            [
                "models/vase.glb",
                "models/vase.glb.model.ron",
                "source/loose.glb"
            ]
        );
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, "source/vase.glb");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pack_names_must_be_inside_the_root() {
        let root = Path::new("/game/assets");
        assert_eq!(
            pack_name(root, &root.join("levels/one.ron")).unwrap(),
            "levels/one.ron"
        );
        assert_eq!(
            pack_name(root, Path::new("input.ron")).unwrap(),
            "input.ron"
        );
        assert!(pack_name(root, Path::new("/game/other/level.ron")).is_err());
        assert!(pack_name(root, Path::new("../level.ron")).is_err());
    }

    /// A material written inline in a scene never passes through `MaterialDesc::parse`, so
    /// without this the one place a face template's mistakes are caught would be the one place
    /// most people write a material.
    #[test]
    fn a_scene_that_writes_a_face_it_cannot_mean_fails_the_cook() {
        use ackee_scene::format::MaterialTemplate;
        let face = |template: MaterialTemplate, skin: bool| EntityDesc {
            name: Some("Head".into()),
            material: Some(MaterialDesc {
                template,
                skin: skin.then(Default::default),
                ..Default::default()
            }),
            ..Default::default()
        };
        let error =
            check_inline_materials("level.ron", &[face(MaterialTemplate::Lit, true)]).unwrap_err();
        assert!(error.contains("`Head`'s material"), "{error}");
        assert!(error.contains("`skin` is for a `Skin` material"), "{error}");
        check_inline_materials("level.ron", &[face(MaterialTemplate::Skin, true)]).unwrap();
        check_inline_materials("level.ron", &[face(MaterialTemplate::Lit, false)]).unwrap();
    }

    /// Quantizing is on for every model the cook touches, so this has to be true: a model
    /// that is not a character -- one primitive, four influences, no morph targets -- comes
    /// out of the cook as the bytes it came out as before, to the byte.
    #[test]
    fn quantizing_leaves_an_ordinary_model_alone() {
        let mut mesh = ackee_asset::MeshData::sphere(0.5, 12, 8);
        let count = mesh.vertex_count();
        mesh.joints = vec![[0, 1, 0, 0]; count];
        mesh.weights = vec![[0.7, 0.3, 0.0, 0.0]; count];
        assert_eq!(mesh.max_influences(), 2);
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let model = ackee_asset::ModelData {
            primitives: vec![ackee_asset::Primitive::new(mesh, None, identity)],
            ..Default::default()
        };
        let before = ackee_asset::cooked::encode_model(&model);
        let mut quantized = model.clone();
        ackee_asset::cooked::quantize_character_meshes(&mut quantized);
        assert_eq!(quantized, model, "the mesh itself is untouched");
        assert_eq!(
            ackee_asset::cooked::encode_model(&quantized),
            before,
            "and so are its cooked bytes"
        );
    }

    /// Every kind is in `ALL`, and cached entries read back as they were written: a kind the
    /// list lacked would panic the cache's writer, and one read back as another would put
    /// the wrong kind in the cook report.
    #[test]
    fn cached_entries_read_back_with_their_kinds() {
        for kind in CookKind::ALL {
            // The match is exhaustive: a new kind fails to compile here until it is listed.
            let listed = match kind {
                CookKind::Strings
                | CookKind::TileSet
                | CookKind::SpriteAtlas
                | CookKind::AtlasPage
                | CookKind::Fracture
                | CookKind::Vat
                | CookKind::Flare
                | CookKind::PostEffect
                | CookKind::Synth
                | CookKind::Model
                | CookKind::ConvexHull
                | CookKind::VirtualGeometry
                | CookKind::VirtualProxy
                | CookKind::VirtualGeometryPage
                | CookKind::ModelSettings
                | CookKind::Texture
                | CookKind::TextureSettings
                | CookKind::TextureLevel
                | CookKind::Environment
                | CookKind::LightProbes
                | CookKind::Sound
                | CookKind::Scene
                | CookKind::Prefab
                | CookKind::Material
                | CookKind::PhysicsMaterial
                | CookKind::Character
                | CookKind::Ragdoll
                | CookKind::AnimationGraph
                | CookKind::Rig
                | CookKind::Retarget
                | CookKind::FaceCapture
                | CookKind::FaceMap
                | CookKind::Groom
                | CookKind::CharacterSidecar
                | CookKind::Foliage
                | CookKind::Terrain
                | CookKind::TerrainTile
                | CookKind::SkyExposure
                | CookKind::Navigation
                | CookKind::OpacityMicromap
                | CookKind::Lut
                | CookKind::InputMap
                | CookKind::Font
                | CookKind::Tags
                | CookKind::Effect
                | CookKind::DataTable
                | CookKind::Data => true,
            };
            assert!(listed);
        }
        let mut sorted = CookKind::ALL.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), CookKind::ALL.len(), "no kind twice");
        let entries: Vec<CookedEntry> = CookKind::ALL
            .iter()
            .enumerate()
            .map(|(index, &kind)| CookedEntry {
                name: format!("entry{index}"),
                kind,
                source_size: index as u64 * 3,
                data: vec![index as u8; index],
                compress: index % 2 == 0,
                meshlets: (index as u32, 2),
                clusters: (3, index as u32),
            })
            .collect();
        let decoded = decode_entries(&encode_entries(&entries, None), None).unwrap();
        assert_eq!(decoded.len(), entries.len());
        for (a, b) in decoded.iter().zip(&entries) {
            assert_eq!(
                (
                    &a.name,
                    a.kind,
                    a.source_size,
                    &a.data,
                    a.compress,
                    a.meshlets,
                    a.clusters
                ),
                (
                    &b.name,
                    b.kind,
                    b.source_size,
                    &b.data,
                    b.compress,
                    b.meshlets,
                    b.clusters
                )
            );
        }
        assert!(decode_entries(&encode_entries(&entries, None)[..20], None).is_none());

        // Large data is stored once by its contents, however many entries carry it.
        let dir = std::env::temp_dir().join(format!("ackee_cook_shared_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = ackee_assetdb::DerivedDataCache::new(dir.clone(), None);
        let big = |name: &str| CookedEntry {
            name: name.into(),
            kind: CookKind::Texture,
            source_size: 0,
            data: vec![7; SHARED_DATA_BYTES * 2],
            compress: true,
            meshlets: (0, 0),
            clusters: (0, 0),
        };
        let first = encode_entries(&[big("a.m0"), big("b.m0")], Some(&cache));
        assert!(first.len() < 1024, "named, not held: {}", first.len());
        let files = |dir: &std::path::Path| -> usize {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|d| std::fs::read_dir(d.unwrap().path()).unwrap().count())
                .sum()
        };
        assert_eq!(files(&dir), 1, "one copy of the data");
        let decoded = decode_entries(&first, Some(&cache)).unwrap();
        assert_eq!(decoded[1].data, big("b.m0").data);
        assert!(
            decode_entries(&first, None).is_none(),
            "the data is in the cache"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

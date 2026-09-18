//! Cooking: a game's asset directory becomes one `.ackpak` content pack.
//!
//! - glTF models are imported and stored as cooked models (no glTF parsing, base64 or PNG
//!   decoding at load time), with the images their materials use as cooked textures.
//! - The startup scene, its prefabs, the material files (`*.material.ron`) and the input map
//!   are parsed, and the models, materials and textures they use must be in the asset
//!   directory, so broken files fail the cook instead of the shipped game.
//! - Textures the scene's and prefabs' materials use become cooked textures (a mip chain in
//!   BC7, BC5 or RGBA8; see [`ackee_asset::CookedTexture`]) under the same name. Other
//!   textures are decoded once to check them and stored as they are; sounds, fonts and other
//!   data files are copied.
//! - Equirectangular sky images (`.hdr`) become cooked environments: the skybox cube map, the
//!   prefiltered specular mips and the irradiance, so a packaged game doesn't filter them at
//!   load time (see [`ackee_asset::environment`]).
//! - Baked light probe volumes (`.probes`, from `ackee bake`) are checked and stored; the
//!   scene's volumes must have been baked.
//! - Physics material files (`*.physmat.ron`) are parsed. Models that `ConvexHull` colliders
//!   use get their hull computed once and stored next to them as `<model>.hull`.
//! - Terrain manifests (`*.terrain.ron`) are loaded with every tile, which checks each tile
//!   against the content hash the manifest records (the same hash its pack entry gets) and that
//!   neighbouring tiles share their edges. Tiles (`.tile`) are checked and stored. The
//!   foliage files the manifest names must exist.
//! - Foliage layers (`*.foliage.ron`) are parsed, and the meshes they name must exist.
//! - `saves/`, hidden files and unknown file types are left out.
//!
//! A packaged player mounts the pack with [`ackee_vfs::mount`] at the directory the scene
//! paths are relative to, and every load reads from it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ackee_asset::{CookedTexture, TextureUsage};
use ackee_scene::format::{
    EntityDesc, MaterialDesc, MeshDesc, PhysicsMaterialDesc, SceneFile, ShapeDesc,
};
use ackee_vfs::PackWriter;

/// What to cook.
#[derive(Debug, Clone)]
pub struct CookOptions {
    /// The asset directory; pack names are relative to it.
    pub root: PathBuf,
    /// The startup scene, validated with its prefabs.
    pub scene: Option<PathBuf>,
    /// The input map, validated.
    pub input: Option<PathBuf>,
    /// Block-compress material textures (BC7 and BC5). Off stores their mip chains as RGBA8,
    /// which renders exactly like the loose files.
    pub compress_textures: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CookKind {
    Model,
    ConvexHull,
    Texture,
    Environment,
    LightProbes,
    Sound,
    Scene,
    Prefab,
    Material,
    PhysicsMaterial,
    Ragdoll,
    Foliage,
    Terrain,
    TerrainTile,
    InputMap,
    Font,
    Data,
}

impl CookKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::ConvexHull => "convex hull",
            Self::Texture => "texture",
            Self::Environment => "environment",
            Self::LightProbes => "light probes",
            Self::Sound => "sound",
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Material => "material",
            Self::PhysicsMaterial => "physics material",
            Self::Ragdoll => "ragdoll",
            Self::Foliage => "foliage",
            Self::Terrain => "terrain",
            Self::TerrainTile => "terrain tile",
            Self::InputMap => "input map",
            Self::Font => "font",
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
}

#[derive(Debug, Default)]
pub struct CookReport {
    pub files: Vec<CookedFile>,
    /// Files left out, relative to the root, with the reason.
    pub skipped: Vec<(String, &'static str)>,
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
}

/// Cooks every asset under `options.root` into a pack.
pub fn cook(options: &CookOptions) -> Result<(PackWriter, CookReport), String> {
    let root = &options.root;
    if !root.is_dir() {
        return Err(format!(
            "asset directory `{}` does not exist",
            root.display()
        ));
    }
    let mut files = Vec::new();
    let mut report = CookReport::default();
    collect(root, root, &mut files, &mut report.skipped)
        .map_err(|e| format!("cannot list `{}`: {e}", root.display()))?;
    files.sort();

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

    let entities = referenced_entities(options, &names);
    let usages = texture_usages(&entities, &names, root);
    let hulls = hull_models(&entities, root);
    let context = CookContext {
        options,
        root,
        names: &names,
        usages: &usages,
        hulls: &hulls,
        scene_name: &scene_name,
        input_name: &input_name,
    };

    // Files are cooked on the worker pool — decoding a glTF and block-compressing its textures
    // is the slowest thing the engine does outside a frame — and their results are written into
    // the pack in the order `files` gives, not the order the workers finished. The pack is
    // therefore byte-identical however many threads cooked it.
    let cooked = ackee_core::tasks::par_map(files, |(name, path)| {
        cook_one(&context, &name, &path).map_err(|e| (name, e))
    });

    let mut pack = PackWriter::new();
    for entries in cooked {
        let entries = entries.map_err(|(_, e)| e)?;
        for entry in entries {
            report.files.push(CookedFile {
                name: entry.name.clone(),
                kind: entry.kind,
                source_size: entry.source_size,
                cooked_size: entry.data.len() as u64,
                meshlets: entry.meshlets.0,
                meshlet_triangles: entry.meshlets.1,
            });
            pack.add(&entry.name, entry.data, entry.compress)
                .map_err(|e| format!("cannot add `{}`: {e}", entry.name))?;
        }
    }
    Ok((pack, report))
}

/// What every file's cook needs to see: the options, and what the whole asset set contains.
/// Shared by reference across the workers, so it is read-only by construction.
struct CookContext<'a> {
    options: &'a CookOptions,
    root: &'a Path,
    names: &'a [String],
    usages: &'a HashMap<String, TextureUsage>,
    hulls: &'a HashSet<String>,
    scene_name: &'a Option<String>,
    input_name: &'a Option<String>,
}

impl CookContext<'_> {
    fn check_references(&self, file: &str, references: Vec<&str>) -> Result<(), String> {
        for reference in references {
            let inside = pack_name(self.root, Path::new(reference)).map_err(|_| {
                format!(
                    "`{file}` uses `{reference}`, which is outside the asset directory `{}`",
                    self.root.display()
                )
            })?;
            if !self.names.contains(&inside) {
                return Err(format!("`{file}` uses `{reference}`, which does not exist"));
            }
        }
        Ok(())
    }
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
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read `{name}`: {e}"))?;
    let source_size = bytes.len() as u64;
    let extension = Path::new(&name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (kind, data, compress) = match extension.as_str() {
        "gltf" | "glb" => {
            let mut model = ackee_asset::load_gltf(path).map_err(|e| e.to_string())?;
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
                });
            }
            ackee_asset::cooked::cook_model_textures(&mut model, context.options.compress_textures);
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
        "png" | "jpg" | "jpeg" => {
            let image = ackee_asset::load_image(path).map_err(|e| e.to_string())?;
            match context.usages.get(name).filter(|usage| usage.is_material()) {
                Some(&usage) => {
                    let texture =
                        CookedTexture::cook(&image, usage, context.options.compress_textures);
                    (
                        CookKind::Texture,
                        ackee_asset::cooked::encode_texture(&texture),
                        true,
                    )
                }
                // Already compressed.
                None => (CookKind::Texture, bytes, false),
            }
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
        "probes" => {
            ackee_asset::cooked::decode_light_probes(&bytes)
                .map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::LightProbes, bytes, true)
        }
        ackee_terrain::TILE_EXTENSION => {
            ackee_terrain::TileData::decode(&bytes).map_err(|e| format!("`{name}`: {e}"))?;
            (CookKind::TerrainTile, bytes, true)
        }
        "wav" => (CookKind::Sound, bytes, true),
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
                    .chain(scene.environment.skybox.as_deref())
                    .collect(),
            )?;
            (CookKind::Scene, bytes, true)
        }
        "ron" if Some(name) == context.input_name.as_deref() => {
            ackee_platform::InputMap::load(path)?;
            (CookKind::InputMap, bytes, true)
        }
        "ron" if name.ends_with(".physmat.ron") => {
            let text = utf8(name, &bytes)?;
            PhysicsMaterialDesc::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::PhysicsMaterial, bytes, true)
        }
        "ron" if name.ends_with(".ragdoll.ron") => {
            let text = utf8(name, &bytes)?;
            ackee_ragdoll::RagdollAsset::parse(text, path).map_err(|e| e.to_string())?;
            (CookKind::Ragdoll, bytes, true)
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
            (CookKind::Terrain, bytes, true)
        }
        "ron" if name.ends_with(".material.ron") => {
            let text = utf8(name, &bytes)?;
            let material = MaterialDesc::parse(text, path).map_err(|e| e.to_string())?;
            context.check_references(
                name,
                material.texture_files().into_iter().flatten().collect(),
            )?;
            (CookKind::Material, bytes, true)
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
            (CookKind::Prefab, bytes, true)
        }
        _ => {
            utf8(name, &bytes)?;
            (CookKind::Data, bytes, true)
        }
    };
    out.push(CookedEntry {
        name: name.to_owned(),
        kind,
        source_size,
        data,
        compress,
        meshlets,
    });
    Ok(out)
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
    };
    let (color, normal, data, sprite) = (
        usage(true, false, false, false),
        usage(false, true, false, false),
        usage(false, false, true, false),
        usage(false, false, false, true),
    );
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
        ] = material.texture_files();
        add(base_color, color);
        add(emissive, color);
        add(normal_map, normal);
        add(metallic_roughness, data);
        add(occlusion, data);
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

/// Files an entity loads: its glTF mesh, its material file or its material's texture maps,
/// its sprite and particle textures, its baked light probes, and its collider's physics
/// material and mesh.
fn asset_references(entity: &EntityDesc) -> Vec<&str> {
    let mesh = entity.mesh.as_ref().and_then(|mesh| match mesh {
        MeshDesc::Gltf(path) => Some(path.as_str()),
        _ => None,
    });
    let material = entity.material.as_ref().map_or([None; 6], |m| {
        let [a, b, c, d, e] = m.texture_files();
        [m.asset.as_deref(), a, b, c, d, e]
    });
    let textures = [
        entity.sprite.as_ref().and_then(|s| s.texture.as_deref()),
        entity.particles.as_ref().and_then(|p| p.texture.as_deref()),
        entity.light_probes.as_ref().map(|p| p.file.as_str()),
        entity.collider.as_ref().and_then(|c| c.material.as_deref()),
        entity.collider.as_ref().and_then(|c| c.shape.mesh()),
        entity.ragdoll.as_ref().and_then(|r| r.asset.as_deref()),
        entity.terrain.as_ref().map(|t| t.asset.as_str()),
    ];
    std::iter::once(mesh)
        .chain(material)
        .chain(textures)
        .flatten()
        .collect()
}

/// Cooks into a pack file.
pub fn cook_to_file(options: &CookOptions, out: &Path) -> Result<CookReport, String> {
    let (pack, report) = cook(options)?;
    pack.write(out)
        .map_err(|e| format!("cannot write `{}`: {e}", out.display()))?;
    Ok(report)
}

/// File types that go into a pack; anything else is skipped.
const PACKED_EXTENSIONS: &[&str] = &[
    "gltf", "glb", "png", "jpg", "jpeg", "hdr", "probes", "tile", "wav", "ogg", "flac", "mp3",
    "ttf", "otf", "ron", "txt", "json", "toml", "csv",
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
        } else if file_name.ends_with(".graph.ron") {
            skipped.push((name, "graphs ship as modules beside the pack"));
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
            } else if extension == "bin" {
                skipped.push((name, "glTF buffers are part of the cooked models"));
            } else {
                skipped.push((name, "unknown file type"));
            }
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

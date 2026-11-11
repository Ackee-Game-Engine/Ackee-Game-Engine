//! "Bake character": a recipe and a pack in, a self-contained character out.
//!
//! What comes back is a binary glTF and a handful of side-cars, as bytes rather than files, so
//! the same function serves the editor's button, the command line and a test. The glTF holds
//! the morphed body with the hidden triangles taken out, the outfits fitted to it, the
//! generated skin and eyes as embedded images, the fifty-two ARKit shapes, the skeleton and the
//! base's clips. Beside it go the levels of detail, a ragdoll, a retarget profile, a rig, the
//! grooms re-rooted onto the new scalp, the shape and cloth side-cars, the skin, eye and teeth
//! materials with the maps they name, the recipe it was baked from, a `*.character.ron` that
//! names all of it, and a `LICENSES.md`.
//!
//! **Where it goes.** A `*.character.ron` and a `*.material.ron` name their files relative to
//! the *asset directory*, and a bake names its own by their bare names, so what comes out is a
//! group of files that belongs at the root of one.
//!
//! **Byte-identical, twice and everywhere.** Nothing in the path from a recipe to these bytes
//! reads the clock, draws from a random source, starts a thread or iterates a hash map, and
//! every sum of floats happens in a fixed order, so two bakes of one recipe are the same bytes
//! and a character can be committed.
//!
//! **Size.** A character is mostly its maps, so what it weighs is what its pack paints. The
//! sample baked from `content/humans` comes to 18.84 MiB across 24 files, at 1K generated maps
//! and a 2K painted skin: the glTF, its two levels of detail, the maps embedded at each level,
//! and the same maps written loose beside the character for its material files to name.
//! [`BakedCharacter::total_bytes`] is what to measure it with, and the generator prints it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ackee_anim::retarget::RetargetProfile;
use ackee_anim::rig::RigAsset;
use ackee_asset::face::ARKIT_SHAPES;
use ackee_asset::{
    ImageData, MaterialData, ModelData, MorphTarget, Primitive, TextureData, TextureRef,
};
use ackee_scene::character::{CharacterAsset, CharacterFace, CharacterHair, CharacterLod};

use crate::arkit::ShapesSidecar;
use crate::base::{COPYRIGHT, HumanBase};
use crate::morph;
use crate::outfit::{self, ClothRegion, ClothSidecar, Outfit};
use crate::pack::HumanPack;
use crate::recipe::{CharacterRecipe, RecipeError};
use crate::skin::{self, MapSizes};
use crate::{ackhair, hair, simplify};

/// How the bake is done.
#[derive(Debug, Clone, PartialEq)]
pub struct BakeOptions {
    pub sizes: MapSizes,
    /// The fraction of the triangles each level below the first keeps.
    pub levels: Vec<f32>,
    /// The screen height each level starts being used at, the first included. One longer than
    /// `levels`.
    pub screen_heights: Vec<f32>,
    /// How many times the pore map repeats across the skin atlas.
    pub micro_tiling: f32,
    /// The head's own texture sheet, in texels. Zero leaves the head on the body's atlas, which
    /// is where every character before Phase 20 kept it.
    ///
    /// The head is cut off the body and repacked into a sheet of its own because MakeHuman's
    /// atlas gives a face about a tenth of the sheet, and a tenth of 2048 is a face six hundred
    /// texels across -- soft under any camera that fills a frame with it. See [`crate::head`].
    pub head_map: u32,
    /// What the ragdoll weighs, in kilograms.
    pub mass: f32,
    /// Each level of detail's own normal map, baked from the full-detail mesh onto the level's
    /// simplified one with the mesh-map baker (Phase 57h), at this many texels a side for the
    /// first level and half as many for each level after; zero (the default) bakes none and
    /// leaves the levels wearing the full-detail maps, as before. What a level's simplifier
    /// took out of its shape comes back as shading: the creases of a knuckle, the line of a
    /// collarbone. Baked on the CPU, the reference, so the bake stays byte-identical.
    pub level_maps: u32,
}

impl Default for BakeOptions {
    fn default() -> Self {
        Self {
            sizes: MapSizes::default(),
            levels: vec![0.5, 0.2],
            screen_heights: vec![1.0, 0.4, 0.15],
            micro_tiling: 52.0,
            head_map: 2048,
            mass: 70.0,
            level_maps: 0,
        }
    }
}

impl BakeOptions {
    /// Small maps and one level: a bake a test can afford.
    pub fn small() -> Self {
        Self {
            sizes: MapSizes::small(),
            levels: vec![0.5],
            screen_heights: vec![1.0, 0.4],
            // Small, but not off: the split is part of what a bake is, and a test that skipped
            // it would be testing a character nobody ships.
            head_map: 64,
            ..Default::default()
        }
    }
}

/// A character, as bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct BakedCharacter {
    /// The name every file shares.
    pub stem: String,
    /// The character itself, `<stem>.glb`.
    pub glb: Vec<u8>,
    /// Everything beside it, by file name.
    pub files: BTreeMap<String, Vec<u8>>,
}

impl BakedCharacter {
    /// The `.glb` and every side-car together.
    pub fn total_bytes(&self) -> usize {
        self.glb.len() + self.files.values().map(Vec::len).sum::<usize>()
    }

    /// Every file including the character itself, by name.
    pub fn all(&self) -> BTreeMap<String, Vec<u8>> {
        let mut all = self.files.clone();
        all.insert(format!("{}.glb", self.stem), self.glb.clone());
        all
    }

    /// Writes the character into a directory, returning each file's path and size.
    pub fn write(&self, root: &Path) -> std::io::Result<Vec<(PathBuf, usize)>> {
        std::fs::create_dir_all(root)?;
        let mut written = Vec::new();
        for (name, bytes) in self.all() {
            let path = root.join(&name);
            std::fs::write(&path, &bytes)?;
            written.push((path, bytes.len()));
        }
        Ok(written)
    }
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Bakes a character.
pub fn bake(
    base: &HumanBase,
    recipe: &CharacterRecipe,
    pack: &HumanPack,
    options: &BakeOptions,
) -> Result<BakedCharacter, RecipeError> {
    recipe.validate(base, &pack.groom_names(), &pack.outfit_names())?;
    let stem = recipe.stem();
    let morphed = morph::apply(base, &recipe.sliders);
    let body_index = base.body_primitive();
    let head_index = base
        .model
        .primitives
        .iter()
        .position(|p| p.name.as_deref() == Some("Head"))
        .unwrap_or(body_index);

    // The body's rest positions before and after, which is what everything fitted follows.
    let before = morphed.before[body_index].clone();
    let after = morphed.model.primitives[body_index].mesh.positions.clone();
    let mut model = morphed.model.clone();

    // The outfits, fitted and then worn.
    let worn: Vec<&Outfit> = recipe
        .outfits
        .iter()
        .filter_map(|name| pack.outfits.get(name))
        .collect();
    let hidden: BTreeSet<u32> = outfit::hidden(&worn);
    if !hidden.is_empty() {
        outfit::strip_hidden(&mut model.primitives[body_index].mesh, &hidden);
    }
    let body_mesh = model.primitives[body_index].mesh.clone();
    let mut cloth = ClothSidecar::default();
    let mut garments: Vec<usize> = Vec::new();
    for outfit in &worn {
        // One primitive per piece, all of them wearing the outfit's one material: what a piece
        // is for is that a simulated part is counted on its own (see `ackee_character::outfit`),
        // not that a dress is two fabrics.
        let material = model.materials.len();
        model.materials.push(outfit.material.clone());
        garments.push(material);
        for piece in &outfit.pieces {
            model.primitives.push(Primitive {
                mesh: piece.fit(&body_mesh, &before, &after),
                material: Some(material),
                transform: IDENTITY,
                name: Some(piece.name.clone()),
                variant_materials: Vec::new(),
            });
            if let Some(region) = &piece.cloth {
                cloth.regions.push(ClothRegion {
                    mesh: piece.name.clone(),
                    ..region.clone()
                });
            }
        }
    }
    cloth.regions.sort_by(|a, b| a.mesh.cmp(&b.mesh));

    // Skin and eyes. A pack that ships painted maps supplies them here, in place of the ones
    // three numbers and a colour would have generated: the numbers still say how rough the skin
    // is, and the colour is still what a pack without a painting falls back to.
    let settings = recipe.skin.settings().expect("the recipe has been checked");
    let iris = recipe.eyes.rgb().expect("the recipe has been checked");
    let mut maps = skin::bake(&settings, iris, options.sizes);
    if let Some(painted) = pack.skin_texture(&recipe.skin.preset) {
        maps.base_colour = painted.clone();
        // The generated occlusion knows where the generated figure's charts put an eye socket,
        // and a painted skin is laid out by whoever painted it.
        maps.occlusion_roughness = skin::plain_occlusion_roughness(&settings, options.sizes.atlas);
    }
    if let Some(painted) = pack.eye_texture(&recipe.eyes.colour) {
        maps.iris = painted.clone();
    }
    // The pore map repeats through the second texture coordinate; the atlas keeps the first.
    // Done before the head is cut off, so that both halves carry the same repeat.
    for primitive in &mut model.primitives {
        if primitive.material == Some(SKIN_MATERIAL) {
            primitive.mesh.uvs1 = primitive
                .mesh
                .uvs
                .iter()
                .map(|uv| [uv[0] * options.micro_tiling, uv[1] * options.micro_tiling])
                .collect();
        }
    }

    // The head, cut off the body and repacked into a sheet of its own.
    // The colour the groom is, so the scalp under it can be darkened towards it: whatever the
    // recipe overrode, else whatever the pack's groom is.
    let hair_colour = recipe.hair.as_ref().and_then(|choice| {
        choice
            .root
            .or_else(|| pack.grooms.get(&choice.groom).map(|g| g.root_colour))
    });
    let head = split_head(
        &mut model,
        body_index,
        &settings,
        &maps,
        hair_colour,
        options,
    );

    // With the head on a sheet of its own, the body's atlas is carrying a face nothing samples:
    // the head island is about a quarter of it and the neck strip another fiftieth, and both
    // are now read through the head's charts at the full resolution the pack painted -- but
    // read at bake time, off `maps.base_colour` above, not at run time. What the character
    // ships is the body's half of a body atlas, so it ships it at half the size. The arms and
    // the hands lose a factor of two they were never seen at; the face gains one and a half.
    if head.is_some() && maps.base_colour.width > 512 {
        maps.base_colour = downscale(&maps.base_colour, 2);
        maps.occlusion_roughness = downscale(&maps.occlusion_roughness, 2);
    }

    // The base has images of its own and its materials already point at them, so the four maps
    // go on the end of the list rather than over the front of it.
    let first_map = model.images.len();
    model.images.extend([
        TextureData::Image(maps.base_colour.clone()),
        TextureData::Image(maps.occlusion_roughness.clone()),
        TextureData::Image(maps.micro_normal.clone()),
        TextureData::Image(maps.iris.clone()),
    ]);
    dress_materials(&mut model.materials, first_map, base);
    dress_outfits(&mut model, &garments, options);
    if let Some(head) = &head {
        let first = model.images.len();
        model.images.extend([
            TextureData::Image(head.base_colour.clone()),
            TextureData::Image(head.normal.clone()),
            TextureData::Image(head.occlusion.clone()),
            TextureData::Image(head.regions.clone()),
        ]);
        if let Some(material) = model.materials.get_mut(head.material) {
            material.base_color_factor = [1.0; 4];
            material.base_color_texture = Some(TextureRef::new(first));
            material.metallic_factor = 0.0;
            material.roughness_factor = head.roughness;
            material.metallic_roughness_texture = None;
            material.normal_texture = Some(TextureRef::new(first + 1));
            material.normal_scale = HEAD_NORMAL_SCALE;
            material.occlusion_texture = Some(TextureRef::new(first + 2));
            material.occlusion_strength = 1.0;
            material.emissive_texture = Some(TextureRef::new(first + 3));
        }
    }

    // The fifty-two, through the table.
    let missing = resolve_shapes(base, &mut model);
    model.morph_names = ARKIT_SHAPES.iter().map(|&name| name.to_owned()).collect();
    model.morph_defaults = vec![0.0; ARKIT_SHAPES.len()];
    model.copyright = Some(COPYRIGHT.into());

    // One level of subdivision, on the head, at the first level of detail only.
    //
    // What a face shows at portrait distance that a body at walking distance does not is its
    // own silhouette: a jaw line, an ear and the outline of a cheek are a chain of straight
    // segments at hm08's density and read as facets however the shading is smoothed, because
    // the outline is geometry and no normal fixes an outline. The levels below keep the coarse
    // mesh, which is what `coarse` is for: they are chosen by screen height, and a head two
    // hundred pixels tall has no silhouette to lose.
    let coarse = model.clone();
    if head.is_some() {
        subdivide_head(&mut model);
    }

    let glb = ackee_asset::export_glb(&model);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    // Levels of detail: the same meshes with fewer triangles, the same skeleton, the same
    // shapes, and maps a power of two smaller each time. They start from the mesh before the
    // head was subdivided.
    let model = coarse;
    let mut levels: Vec<(u32, Vec<String>, f32)> = vec![(
        0,
        sorted_names(&model),
        *options.screen_heights.first().unwrap_or(&1.0),
    )];
    for (step, &fraction) in options.levels.iter().enumerate() {
        let level = step as u32 + 1;
        let mut lod = model.clone();
        for primitive in &mut lod.primitives {
            let target = ((primitive.mesh.indices.len() / 3) as f32 * fraction).ceil() as usize;
            primitive.mesh = simplify::simplify(&primitive.mesh, target.max(4));
            primitive.name = primitive
                .name
                .as_ref()
                .map(|name| format!("{name}_LOD{level}"));
        }
        let shrink = 1 << level;
        lod.images = lod
            .images
            .iter()
            .map(|image| TextureData::Image(downscale(&image.image(), shrink)))
            .collect();
        // Its own normal maps from the full-detail mesh, where asked for (Phase 57h).
        if options.level_maps > 0 {
            bake_level_maps(&model, &mut lod, (options.level_maps >> step).max(16));
        }
        // A level plays no clips of its own; the character's skeleton drives it.
        lod.animations.clear();
        let name = format!("{stem}_lod{level}.glb");
        files.insert(name, ackee_asset::export_glb(&lod));
        levels.push((
            level,
            sorted_names(&lod),
            options
                .screen_heights
                .get(level as usize)
                .copied()
                .unwrap_or(0.1),
        ));
    }
    files.insert(format!("{stem}.lods.ron"), lods_ron(&levels).into_bytes());

    // The shapes side-car: which targets are the ARKit ones, and which of them are silent.
    let shapes = ShapesSidecar {
        shapes: ARKIT_SHAPES
            .iter()
            .filter(|name| !missing.contains(**name))
            .map(|&name| (name.to_owned(), name.to_owned()))
            .collect(),
        missing: missing.iter().cloned().collect(),
    };
    files.insert(
        format!("{stem}{}", crate::arkit::SHAPES_SUFFIX),
        shapes.to_ron().into_bytes(),
    );
    if !cloth.regions.is_empty() {
        files.insert(
            format!("{stem}{}", outfit::CLOTH_SUFFIX),
            cloth.to_ron().into_bytes(),
        );
    }

    // The skeleton's three descriptions.
    let mut ragdoll_file = None;
    if let Some(skeleton) = &model.skeleton {
        files.insert(
            format!("{stem}.retarget.ron"),
            RetargetProfile::detect(skeleton).to_ron().into_bytes(),
        );
        files.insert(
            format!("{stem}.rig.ron"),
            RigAsset::detect(skeleton).to_ron().into_bytes(),
        );
        let generate = ackee_ragdoll::generate::GenerateOptions {
            total_mass: options.mass,
            ..Default::default()
        };
        if let Some(ragdoll) = ackee_ragdoll::generate(skeleton, Some(&body_mesh), &generate) {
            let name = format!("{stem}.ragdoll.ron");
            files.insert(name.clone(), ragdoll.to_ron().into_bytes());
            ragdoll_file = Some(name);
        }
    }

    // The grooms, re-rooted onto the scalp where it now is.
    let head_before = &morphed.before[head_index];
    let head_after = &morphed.model.primitives[head_index].mesh.positions;
    let mut grooms: Vec<(String, String, bool)> = Vec::new();
    let mut chosen: Vec<&ackhair::Groom> = pack.always_worn();
    if let Some(choice) = &recipe.hair
        && let Some(groom) = pack.grooms.get(&choice.groom)
    {
        chosen.push(groom);
    }
    chosen.sort_by(|a, b| a.name.cmp(&b.name));
    for groom in chosen {
        let mut groom = groom.clone();
        if let Some(choice) = &recipe.hair
            && choice.groom == groom.name
        {
            if let Some(root) = choice.root {
                groom.root_colour = root;
            }
            if let Some(tip) = choice.tip {
                groom.tip_colour = tip;
            }
        }
        hair::refit(&mut groom, head_before, head_after);
        let file = format!(
            "{stem}.{}{}",
            ackhair::safe_name(&groom.name),
            ackhair::SUFFIX
        );
        files.insert(file.clone(), ackhair::encode(&groom));
        grooms.push((
            file,
            pack.groom_joint(&groom.name).to_owned(),
            pack.groom_swings(&groom.name),
        ));
    }

    // The skin, eyes and teeth as materials the engine can shade as what they are. The maps go
    // beside them as PNGs, because a `*.material.ron` names files rather than reaching into a
    // glTF's image list; the glb keeps its own embedded copies so that the `.glb` on its own is
    // still a whole character.
    let materials = face_materials(&stem, base, &maps, head.as_ref(), options, &mut files);

    // The recipe it was baked from, so the creator can reopen this character rather than
    // rebuild it from memory. The cook leaves it out of the pack: it is what a character was
    // made from, not part of one.
    let recipe_file = format!("{stem}{}", crate::recipe::CREATOR_SUFFIX);
    files.insert(recipe_file.clone(), recipe.to_ron().into_bytes());

    // The file that names all of it.
    let asset = CharacterAsset {
        model: format!("{stem}.glb"),
        lods: levels
            .iter()
            .skip(1)
            .map(|(level, _, screen_height)| CharacterLod {
                model: format!("{stem}_lod{level}.glb"),
                screen_height: *screen_height,
            })
            .collect(),
        lod_primitives: false,
        ragdoll: ragdoll_file,
        animations: Vec::new(),
        animation_graph: None,
        rig: Some(format!("{stem}.rig.ron")),
        retarget: Some(format!("{stem}.retarget.ron")),
        hair: grooms
            .iter()
            .map(|(file, joint, swings)| CharacterHair {
                groom: file.clone(),
                joint: joint.clone(),
                // Whether a groom swings is the one thing a bake knows and the engine would
                // otherwise have to guess from the file's name: brows and lashes hold their
                // groomed shape, everything else moves. Written down here, a renamed file is
                // still lashes. `material` is reserved and nothing reads it, so nothing writes
                // it; the colour, the shading and the physics are the artist's to set and are
                // left at what the renderer and `ackee_anim` agree on.
                simulate: Some(*swings),
                ..Default::default()
            })
            .collect(),
        cloth: if cloth.regions.is_empty() {
            Vec::new()
        } else {
            vec![format!("{stem}{}", outfit::CLOTH_SUFFIX)]
        },
        materials,
        variant: None,
        face: Some(CharacterFace {
            map: None,
            jaw: face_joint(&model, "jaw"),
            left_eye: face_joint(&model, "leftEye"),
            right_eye: face_joint(&model, "rightEye"),
        }),
        sockets: Vec::new(),
        morphs: BTreeMap::new(),
        events: BTreeMap::new(),
        sync_markers: BTreeMap::new(),
        foot_sync_markers: false,
        root_motion: false,
        recipe: Some(recipe_file),
        shapes: Some(format!("{stem}{}", crate::arkit::SHAPES_SUFFIX)),
        ..Default::default()
    };
    files.insert(
        format!("{stem}{}", ackee_scene::character::CHARACTER_SUFFIX),
        asset.to_ron().into_bytes(),
    );

    let baked = BakedCharacter {
        stem: stem.clone(),
        glb,
        files,
    };
    let mut baked = baked;
    baked.files.insert(
        "LICENSES.md".to_owned(),
        licenses(&baked, recipe).into_bytes(),
    );
    Ok(baked)
}

/// The material index the skin wears, which is the one the generated base gives it.
const SKIN_MATERIAL: usize = 0;

/// How far behind the front of the cornea the iris sits, as a fraction of the iris's own radius.
///
/// The chamber between the two is about 3 mm deep, which is 0.264 of the way round an 11.36 mm
/// eyeball, against the iris's own 30 degrees -- so 0.264 / 0.524, and the ratio holds whatever
/// size the eyeball is because both ends of it are angles. This is what gives the iris its
/// parallax: look at an eye from the side and the pupil is not under the middle of the cornea.
const ANTERIOR_CHAMBER: f32 = 0.70;

/// The `*.material.ron` files a baked character wears, and the PNGs they name.
///
/// The glTF materials say metallic-roughness, which is what glTF has; these say skin, an eye
/// and teeth, which is what a face is. The difference is the whole of the difference between a
/// head and a mannequin's head, and it cannot live in the glb because glTF has no word for it.
///
/// The maps are written beside the material files rather than pulled out of the glb, because a
/// material file names files. The glb keeps its embedded copies: a `.glb` opened on its own is
/// still a whole character, and the copies cost a fraction of what the levels of detail do.
///
/// Returns the map for `CharacterAsset::materials`, keyed by the glTF material's name -- which
/// is how a character says "whatever wears `Skin`, wear this instead", and is why a level of
/// detail gets the same treatment without naming anything.
fn face_materials(
    stem: &str,
    base: &HumanBase,
    maps: &skin::SkinMaps,
    head: Option<&HeadMaps>,
    options: &BakeOptions,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> BTreeMap<String, String> {
    let base_colour = format!("{stem}_skin_base_colour.png");
    let orm = format!("{stem}_skin_occlusion_roughness.png");
    let pores = format!("{stem}_skin_pores.png");
    let eye = format!("{stem}_eye.png");
    let eye_file = eye.clone();
    for (name, image) in [
        (&base_colour, &maps.base_colour),
        (&orm, &maps.occlusion_roughness),
        (&pores, &maps.micro_normal),
        (&eye, &maps.iris),
    ] {
        files.insert(name.clone(), png(image));
    }

    let skin = ackee_scene::format::MaterialDesc {
        template: ackee_scene::format::MaterialTemplate::Skin,
        base_color: [1.0; 4],
        texture: Some(base_colour),
        // Occlusion in red and roughness in green, which is one image read twice.
        metallic_roughness_map: Some(orm.clone()),
        occlusion_map: Some(orm),
        metallic: 0.0,
        // The preset's roughness is painted into the map's green, varying over the body, so
        // the factor is one and the map decides.
        roughness: 1.0,
        micro_map: Some(pores.clone()),
        skin: Some(ackee_scene::format::SkinDesc {
            // The same repeat the glb's second UV set bakes in, done in the shader instead.
            micro_tiling: options.micro_tiling,
            micro_strength: SKIN_MICRO_STRENGTH,
            // The body's occlusion map is one image read twice, so its green is the roughness
            // and not a cavity. Reading it as one darkened every specular on the body by the
            // roughness, which is not a thing a cavity means. The head has a cavity map of its
            // own; the body has none, and says so.
            cavity_strength: 0.0,
            // Without a region mask the four numbers would all apply at once, so they stay at
            // one: the head's material is the one that has a mask to drive them.
            fuzz: 0.25,
            ..Default::default()
        }),
        layers: skin_layers(),
        ..Default::default()
    };
    let eyes = ackee_scene::format::MaterialDesc {
        template: ackee_scene::format::MaterialTemplate::Eye,
        base_color: [1.0; 4],
        // One generated image is both: the white of the eye where the shader wants a sclera,
        // and the iris where it wants an iris, painted in the place the eye's own chart puts
        // it. So the same file goes in both slots and each samples its own part of it.
        texture: Some(eye.clone()),
        region_map: Some(eye),
        roughness: 0.12,
        eye: Some(ackee_scene::format::EyeDesc {
            // The eye chart is the ball seen face on, so the iris is a circle in the middle of
            // it and one radius describes it -- which is the one number the template has.
            iris_centre: crate::figure::IRIS_CENTRE,
            iris_radius: crate::figure::IRIS_RADIUS[0],
            iris_depth: crate::figure::IRIS_RADIUS[0] * ANTERIOR_CHAMBER,
            texture_pupil: crate::skin::PAINTED_PUPIL,
            veins: 0.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    let teeth = ackee_scene::format::MaterialDesc {
        template: ackee_scene::format::MaterialTemplate::Teeth,
        base_color: [0.94, 0.92, 0.88, 1.0],
        metallic: 0.0,
        roughness: 0.30,
        teeth: Some(Default::default()),
        ..Default::default()
    };
    let mut descriptions: BTreeMap<String, ackee_scene::format::MaterialDesc> = BTreeMap::from([
        ("Skin".to_owned(), skin),
        ("Eyes".to_owned(), eyes),
        ("Teeth".to_owned(), teeth),
    ]);
    // The head, where a face has enough texels to be a face: its own magnified base colour, a
    // normal and a cavity derived from that base colour's own high-frequency luminance, and a
    // region mask that says which part of a face each texel is.
    if let Some(head) = head {
        let head_colour = format!("{stem}_head_base_colour.png");
        let head_normal = format!("{stem}_head_normal.png");
        let head_occlusion = format!("{stem}_head_occlusion.png");
        let head_regions = format!("{stem}_head_regions.png");
        for (name, image) in [
            (&head_colour, &head.base_colour),
            (&head_normal, &head.normal),
            (&head_occlusion, &head.occlusion),
            (&head_regions, &head.regions),
        ] {
            files.insert(name.clone(), png(image));
        }
        descriptions.insert(
            HEAD_MATERIAL_NAME.to_owned(),
            ackee_scene::format::MaterialDesc {
                template: ackee_scene::format::MaterialTemplate::Skin,
                base_color: [1.0; 4],
                texture: Some(head_colour),
                normal_map: Some(head_normal),
                normal_scale: HEAD_NORMAL_SCALE,
                // No metallic-roughness map: the preset's roughness is the factor and the
                // region mask is what varies it over a face.
                metallic: 0.0,
                roughness: head.roughness,
                occlusion_map: Some(head_occlusion),
                region_map: Some(head_regions),
                micro_map: Some(pores),
                skin: Some(ackee_scene::format::SkinDesc {
                    micro_tiling: head.micro_tiling,
                    micro_strength: SKIN_MICRO_STRENGTH,
                    // Here the green of the occlusion map really is a cavity, so it counts.
                    cavity_strength: 0.75,
                    region_roughness: HEAD_REGION_ROUGHNESS,
                    fuzz: 0.30,
                    ..Default::default()
                }),
                layers: skin_layers(),
                ..Default::default()
            },
        );
    }
    // What the base asks for on top: a tongue, a sheet of alpha-cut brow cards, and an eye
    // whose iris is where its own painting put it rather than where the generated chart does.
    for part in &base.parts {
        let mut desc = ackee_scene::format::MaterialDesc {
            template: part.template,
            base_color: part.base_color,
            metallic: 0.0,
            roughness: part.roughness,
            double_sided: part.double_sided,
            alpha_cutoff: part.alpha_cutoff,
            eye: part.eye.clone(),
            ..Default::default()
        };
        if let Some((suffix, image)) = &part.texture {
            let file = format!("{stem}_{suffix}.png");
            files.insert(file.clone(), png(image));
            desc.texture = Some(file);
        }
        if part.template == ackee_scene::format::MaterialTemplate::Eye {
            desc.texture = Some(eye_file.clone());
            desc.region_map = Some(eye_file.clone());
        }
        descriptions.insert(part.material.clone(), desc);
    }

    let mut named = BTreeMap::new();
    for (material_name, desc) in descriptions {
        let file = format!("{stem}.{material_name}.material.ron");
        files.insert(file.clone(), desc.to_ron().into_bytes());
        named.insert(material_name, file);
    }
    named
}

/// An image as PNG bytes, encoded exactly the way `ackee_asset::export_glb` encodes the copies
/// it embeds -- the same encoder with the same settings -- so a map written twice is written
/// the same twice and two bakes of one recipe stay byte-identical.
pub(crate) fn png(image: &ImageData) -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            &image.rgba8,
            image.width,
            image.height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("writing a PNG into memory cannot fail");
    bytes
}

/// Skin's index of refraction, and with it how much light bounces off rather than going in.
///
/// 1.4 is the measured value for the outermost layer of skin, against the 1.5 every
/// metallic-roughness material assumes: a reflectance of 0.028 rather than 0.040, which is
/// thirty per cent less specular. It matters here because the specular was until now being
/// quietly cut by a "cavity" that was really the roughness map read a second time (see the
/// `Skin` material below), and taking that away without this would leave a face shinier than a
/// face is.
fn skin_layers() -> ackee_scene::format::MaterialLayersDesc {
    ackee_scene::format::MaterialLayersDesc {
        ior: 1.40,
        ..Default::default()
    }
}

/// How strongly the tiling pore normal counts on skin.
///
/// Lower than it was, because the map under it is no longer a canvas weave: what is wanted is
/// a break-up of the highlight that a close-up only just finds, not relief in the diffuse.
const SKIN_MICRO_STRENGTH: f32 = 0.32;

/// How strongly the head's derived normal map counts once it is on the surface.
///
/// A quarter of what a sculpted normal map would take. What is in it was inferred from a
/// photograph's shading rather than measured off a face, so it is worth something and not worth
/// everything: enough to break the specular where the skin creases, not enough to turn a
/// freckle into a bump.
const HEAD_NORMAL_SCALE: f32 = 0.55;

/// How much relief the high-pass of the diffuse is read back as, before that scale.
const HEAD_DETAIL: f32 = 4.5;

/// How far above the cut the head's derived detail has come fully in, in metres.
///
/// Three centimetres of neck. The body below the cut has no derived detail at all -- its atlas
/// has no resolution to derive any from -- and a step from full detail to none would be a line
/// drawn round a throat. Fading it over a band puts the change where nothing changes.
const HEAD_DETAIL_FADE: f32 = 0.030;

/// What the head's own sheet holds.
pub(crate) struct HeadMaps {
    /// The material the `Head` primitive wears, in [`ModelData::materials`].
    pub material: usize,
    pub base_colour: ImageData,
    pub normal: ImageData,
    /// Occlusion in R, cavity in G.
    pub occlusion: ImageData,
    /// The region mask: lips, T-zone, cheeks, under-eye, one per channel.
    pub regions: ImageData,
    /// How many times the pore map repeats across the head's own UVs, which is the body's
    /// repeat divided by how much the repack magnified them.
    pub micro_tiling: f32,
    pub roughness: f32,
}

/// Cuts the head off the skin primitive and builds the sheet it is textured from.
///
/// Returns `None` when there is nothing to cut -- no skin primitive, a mesh with no triangles
/// on one side of the neck, a base that already has a head of its own (the generated figure
/// does, and two primitives called `Head` are one mesh at two levels of detail as far as the
/// side-car can tell), or `head_map` set to zero, which is how a caller asks for the character
/// every bake before Phase 20 produced.
fn split_head(
    model: &mut ModelData,
    body_index: usize,
    settings: &skin::SkinSettings,
    maps: &skin::SkinMaps,
    hair_colour: Option<[f32; 3]>,
    options: &BakeOptions,
) -> Option<HeadMaps> {
    if options.head_map == 0 {
        return None;
    }
    if model
        .primitives
        .iter()
        .any(|p| p.name.as_deref() == Some(HEAD_PRIMITIVE))
    {
        return None;
    }
    let body = model.primitives.get(body_index)?;
    if body.material != Some(SKIN_MATERIAL) {
        return None;
    }
    let cut = crate::head::neck_cut(&body.mesh);
    let split = crate::head::split(&body.mesh, cut)?;
    let charts = crate::head::Charts::pack(&split.head);
    let mut head = split.head;
    charts.remap(&mut head);
    let micro_tiling = options.micro_tiling / charts.scale.max(1e-3);
    head.uvs1 = head
        .uvs
        .iter()
        .map(|uv| [uv[0] * micro_tiling, uv[1] * micro_tiling])
        .collect();

    // How far above the cut a texel is, in the head's own sheet. Everything derived is faded
    // out through it, so the detail dies before the seam rather than stopping at it: the body
    // below has none, and a step from full detail to none is a line across a neck.
    let band = HEAD_DETAIL_FADE;
    let fade: Vec<f32> = head
        .positions
        .iter()
        .map(|p| crate::surface::smoothstep(cut, cut + band, p[1]))
        .collect();
    let painted = crate::head::rasterize(&head, &fade, (options.head_map / 4).max(8), 6);

    let mut base_colour = crate::head::base_colour(
        &charts,
        &maps.base_colour,
        &painted,
        options.head_map,
        HEAD_SHARPEN,
        HEAD_GRAIN,
    );
    // The scalp under the groom, darkened towards it.
    if let Some(hair) = hair_colour {
        crate::head::shade_scalp(&mut base_colour, &head, hair);
    }
    let detail = crate::head::detail(
        &base_colour,
        &painted,
        HEAD_DETAIL,
        (options.head_map / 2).max(8),
    );
    let regions = crate::head::region_map(&head, (options.head_map / 4).max(8));

    let material = model.materials.len();
    let mut skin_material = model
        .materials
        .get(SKIN_MATERIAL)
        .cloned()
        .unwrap_or_default();
    skin_material.name = Some(HEAD_MATERIAL_NAME.to_owned());
    model.materials.push(skin_material);
    model.primitives[body_index].mesh = split.body;
    model.primitives.push(Primitive {
        mesh: head,
        material: Some(material),
        transform: IDENTITY,
        name: Some(HEAD_PRIMITIVE.to_owned()),
        variant_materials: Vec::new(),
    });
    Some(HeadMaps {
        material,
        base_colour,
        normal: detail.normal,
        occlusion: detail.occlusion,
        regions,
        micro_tiling,
        roughness: settings.roughness,
    })
}

/// What the head's primitive and its material are called. The character file hangs the head's
/// `*.material.ron` on the second of these, and a level of detail lists the first.
pub const HEAD_PRIMITIVE: &str = "Head";
pub const HEAD_MATERIAL_NAME: &str = "Head";

/// How hard the magnified sheet is sharpened back up, and how much generated grain goes over
/// it. Both are small: a sharpened photograph is still that photograph.
const HEAD_SHARPEN: f32 = 0.55;
const HEAD_GRAIN: f32 = 0.10;

/// What each channel of the head's region mask does to its roughness.
///
/// Lips are wet and smooth, the T-zone is oily, a cheek is whatever the painting painted, and
/// the skin under an eye is thin enough to be a little shinier than the cheek beside it. The
/// shader normalises the mask by its own sum, so a texel no region claims keeps the material's
/// roughness and the four numbers never multiply each other.
const HEAD_REGION_ROUGHNESS: [f32; 4] = [0.62, 0.82, 1.0, 0.92];

/// Subdivides the `Head` primitive in place, returning what it came to.
fn subdivide_head(model: &mut ModelData) -> Option<(usize, usize)> {
    let head = model
        .primitives
        .iter_mut()
        .find(|primitive| primitive.name.as_deref() == Some(HEAD_PRIMITIVE))?;
    head.mesh = crate::head::subdivide(&head.mesh);
    Some((head.mesh.positions.len(), head.mesh.indices.len() / 3))
}

/// How many times the weave repeats across a garment's UVs, and how large its maps are.
///
/// MakeHuman's garment charts run roughly a metre of cloth across the unit square, so sixteen
/// repeats of a sixteen-thread tile puts a thread at about two and a half millimetres -- an
/// oxford shirting. Finer than that and the map is under a pixel at conversation distance,
/// which is not a weave but a moiré of one.
const WEAVE_TILING: f32 = 52.0;
const WEAVE_MAP: u32 = 256;

/// The sheen a cotton shirting throws at a grazing angle, and how tight that lobe is.
///
/// Phase 19's `KHR_materials_sheen`. It is most of what separates cloth from paper: the light
/// that grazes a weave is scattered forward by the fibre standing up off it, so a shirt has a
/// bright rim along every fold that its diffuse cannot account for.
const WEAVE_SHEEN: [f32; 3] = [0.30, 0.29, 0.27];
const WEAVE_SHEEN_ROUGHNESS: f32 = 0.32;

/// Gives every garment the pack is wearing a woven cloth to be made of.
///
/// The maps tile, so they ride on the second UV set the way the pores do, and the repeat is
/// baked into that set rather than into a texture transform -- glTF's transform extension
/// applies to one map at a time and this is two of them. What the garment keeps is its own
/// colour and its own base roughness; what it gains is the weave under them and the sheen the
/// weave implies.
fn dress_outfits(model: &mut ModelData, garments: &[usize], options: &BakeOptions) {
    if garments.is_empty() {
        return;
    }
    let roughness = garments
        .first()
        .and_then(|&index| model.materials.get(index))
        .map(|material| material.roughness_factor)
        .unwrap_or(0.62);
    let maps = crate::weave::bake(WEAVE_MAP.min(options.sizes.micro.max(8)), roughness);
    let first = model.images.len();
    model.images.extend([
        TextureData::Image(maps.normal),
        TextureData::Image(maps.occlusion_roughness),
    ]);
    for &index in garments {
        let Some(material) = model.materials.get_mut(index) else {
            continue;
        };
        material.normal_texture = Some(TextureRef {
            image: first,
            uv_set: 1,
        });
        material.normal_scale = 1.0;
        material.metallic_roughness_texture = Some(TextureRef {
            image: first + 1,
            uv_set: 1,
        });
        // The map's green already carries the factor, so the factor is one and the map decides.
        material.roughness_factor = 1.0;
        material.occlusion_texture = Some(TextureRef {
            image: first + 1,
            uv_set: 1,
        });
        material.occlusion_strength = 1.0;
        material.extensions.sheen_color = WEAVE_SHEEN;
        material.extensions.sheen_roughness = WEAVE_SHEEN_ROUGHNESS;
    }
    for primitive in &mut model.primitives {
        if primitive.material.is_some_and(|m| garments.contains(&m)) {
            primitive.mesh.uvs1 = primitive
                .mesh
                .uvs
                .iter()
                .map(|uv| [uv[0] * WEAVE_TILING, uv[1] * WEAVE_TILING])
                .collect();
        }
    }
}

/// Hangs the generated maps on the base's materials, which begin at `first` in the image list.
fn dress_materials(materials: &mut [MaterialData], first: usize, base: &HumanBase) {
    if let Some(skin) = materials.get_mut(SKIN_MATERIAL) {
        skin.base_color_factor = [1.0, 1.0, 1.0, 1.0];
        skin.base_color_texture = Some(TextureRef::new(first));
        skin.metallic_factor = 0.0;
        skin.roughness_factor = 1.0;
        skin.metallic_roughness_texture = Some(TextureRef::new(first + 1));
        skin.occlusion_texture = Some(TextureRef::new(first + 1));
        skin.occlusion_strength = 1.0;
        // **No normal map.** The pore map used to be hung here, tiled through the second UV
        // set, so that a plain glTF viewer would see pores. The renderer read it too -- a
        // material with a normal map takes the normal map path -- and then applied the same
        // pore map a second time through the skin template's own micro path, which has the
        // distance fade the tiled one has not. Two copies of one tiled map, one of them at a
        // fixed repeat with no fade, is what put the woven canvas over the face: at fifty-two
        // repeats of a 512 map over a 2K atlas the pores are far below a pixel on a body, and
        // what is left of a lattice below a pixel is a moiré of it. The pores now arrive once,
        // through `micro_map`, where `micro_fade` can retire them.
        skin.normal_texture = None;
        skin.normal_scale = 1.0;
    }
    // Whichever material the eyes wear, found by the primitive name: the generated base puts it
    // second and a base that also has a tongue and a sheet of brows does not.
    let eyes = base
        .model
        .primitives
        .iter()
        .find(|primitive| primitive.name.as_deref() == Some("Eyes"))
        .and_then(|primitive| primitive.material)
        .unwrap_or(1);
    if let Some(eyes) = materials.get_mut(eyes) {
        eyes.base_color_texture = Some(TextureRef::new(first + 3));
    }
}

/// The joint that plays a humanoid role, for a `*.character.ron` face.
///
/// By role rather than by name, because a base built from somebody else's library calls its
/// eyes `eye.L` and `eye.R`, and a face that named joints the skeleton has not got would turn
/// nothing and say nothing about it.
fn face_joint(model: &ModelData, role: &str) -> Option<String> {
    let skeleton = model.skeleton.as_ref()?;
    RetargetProfile::detect(skeleton).roles.get(role).cloned()
}

/// Turns each primitive's expression targets into the fifty-two, and returns the ARKit shapes
/// nothing on the character has anything for.
///
/// The shapes with no content anywhere are still carried, on the smallest primitive, so a
/// character always has the whole vocabulary and a performance never fails to find a name.
fn resolve_shapes(base: &HumanBase, model: &mut ModelData) -> BTreeSet<String> {
    let mut resolved: Vec<Vec<MorphTarget>> = Vec::new();
    for primitive in &model.primitives {
        let count = primitive.mesh.positions.len();
        resolved.push(base.arkit.resolve(&primitive.mesh.morph_targets, count));
    }
    let missing: BTreeSet<String> = ARKIT_SHAPES
        .iter()
        .filter(|&&name| {
            resolved.iter().all(|targets| {
                targets
                    .iter()
                    .find(|target| target.name == name)
                    .is_none_or(|target| target.indices.is_empty())
            })
        })
        .map(|&name| name.to_owned())
        .collect();
    let smallest = model
        .primitives
        .iter()
        .enumerate()
        .min_by_key(|(_, primitive)| primitive.mesh.positions.len())
        .map(|(index, _)| index)
        .unwrap_or(0);
    for (index, primitive) in model.primitives.iter_mut().enumerate() {
        let targets = std::mem::take(&mut resolved[index]);
        primitive.mesh.morph_targets = targets
            .into_iter()
            .filter(|target| {
                !target.indices.is_empty() || (index == smallest && missing.contains(&target.name))
            })
            .collect();
    }
    missing
}

/// The glTF mesh names of a model, sorted, as a level of detail group lists them.
fn sorted_names(model: &ModelData) -> Vec<String> {
    let mut names: Vec<String> = model
        .primitives
        .iter()
        .filter_map(|primitive| primitive.name.clone())
        .collect();
    names.sort();
    names
}

/// A primitive as the mesh-map baker reads it, in its bind pose.
fn bake_mesh(mesh: &ackee_asset::MeshData) -> ackee_bake::mesh_maps::BakeMesh {
    use glam::{Vec2, Vec3};
    let count = mesh.positions.len();
    ackee_bake::mesh_maps::BakeMesh {
        positions: mesh.positions.iter().map(|&p| Vec3::from(p)).collect(),
        normals: (0..count)
            .map(|v| Vec3::from(mesh.normals.get(v).copied().unwrap_or([0.0, 1.0, 0.0])))
            .collect(),
        uvs: (0..count)
            .map(|v| Vec2::from(mesh.uvs.get(v).copied().unwrap_or([0.0, 0.0])))
            .collect(),
        indices: match mesh.indices.is_empty() {
            true => (0..count as u32).collect(),
            false => mesh.indices.clone(),
        },
    }
}

/// Bakes each primitive of a level of detail a tangent-space normal map of its full-detail
/// primitive (`full`'s of the same index) onto its own UVs, `size` texels a side, and dresses it
/// in a copy of its material wearing that map. Rays start 1% of the primitive's size out along
/// its normals, which covers what the simplifier moves a surface. A primitive with no UVs or no
/// material keeps what it had; texels no ray met are flat.
fn bake_level_maps(full: &ModelData, lod: &mut ModelData, size: u32) {
    for (index, primitive) in lod.primitives.iter_mut().enumerate() {
        let (Some(source), Some(material)) = (full.primitives.get(index), primitive.material)
        else {
            continue;
        };
        if primitive.mesh.uvs.is_empty() || lod.materials.get(material).is_none() {
            continue;
        }
        let low = bake_mesh(&primitive.mesh);
        let high = bake_mesh(&source.mesh);
        let (mut min, mut max) = (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN));
        for &p in &high.positions {
            min = min.min(p);
            max = max.max(p);
        }
        let extent = (max - min).length();
        if extent.is_nan() || extent <= 0.0 {
            continue;
        }
        let settings = ackee_bake::mesh_maps::MeshMapSettings {
            width: size,
            height: size,
            ray_distance: extent * 0.01,
            ao_rays: 1,
            thickness_rays: 1,
            ..Default::default()
        };
        let maps = ackee_bake::mesh_maps::bake_maps(&low, &high, &settings);
        lod.images.push(TextureData::Image(ImageData {
            width: size,
            height: size,
            rgba8: maps.normal_rgba8(),
        }));
        let mut dressed = lod.materials[material].clone();
        dressed.normal_texture = Some(TextureRef::new(lod.images.len() - 1));
        dressed.normal_scale = 1.0;
        lod.materials.push(dressed);
        primitive.material = Some(lod.materials.len() - 1);
    }
}

/// `<stem>.lods.ron`, written by hand so that the floats come out the way the reference asks.
fn lods_ron(levels: &[(u32, Vec<String>, f32)]) -> String {
    let mut text = String::from("(\n    levels: [\n");
    for (level, meshes, screen_height) in levels {
        let names: Vec<String> = meshes.iter().map(|name| format!("\"{name}\"")).collect();
        text.push_str(&format!(
            "        (level: {level}, meshes: [{}], screen_height: {}),\n",
            names.join(", "),
            decimal(*screen_height)
        ));
    }
    text.push_str("    ],\n)\n");
    text
}

/// A float with a decimal point in it, as the side-car reference requires.
fn decimal(value: f32) -> String {
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0');
    if trimmed.ends_with('.') {
        format!("{trimmed}0")
    } else {
        trimmed.to_owned()
    }
}

/// An image a whole number of times smaller, by averaging each block of texels.
fn downscale(image: &ImageData, factor: u32) -> ImageData {
    let factor = factor.max(1);
    let width = (image.width / factor).max(1);
    let height = (image.height / factor).max(1);
    if width == image.width && height == image.height {
        return image.clone();
    }
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let mut total = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..factor {
                for dx in 0..factor {
                    let (sx, sy) = (x * factor + dx, y * factor + dy);
                    if sx >= image.width || sy >= image.height {
                        continue;
                    }
                    let pixel = image.pixel(sx, sy);
                    for k in 0..4 {
                        total[k] += pixel[k] as u32;
                    }
                    count += 1;
                }
            }
            let count = count.max(1);
            for value in total {
                rgba8.push((value / count) as u8);
            }
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// The `LICENSES.md` a baked character carries.
pub fn licenses(baked: &BakedCharacter, recipe: &CharacterRecipe) -> String {
    let mut text = format!("# `{}`, and where it came from\n\n", recipe.name);
    text.push_str(
        "This character was baked by Ackee Engine's character creator out of the generated \
         content pack in `content/humans`. Every file below — the mesh, the skeleton, the \
         skin and eye textures, the clothes, the hair, the ragdoll and the rig — was produced \
         by code in this repository from a recipe of numbers. Nothing was downloaded, scanned \
         or adapted from anywhere else, so all of it is this repository's own work and is \
         released under \
         [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).\n\n",
    );
    text.push_str("| File | What it is |\n|---|---|\n");
    let describe = |name: &str| -> &'static str {
        if name.ends_with(".lods.ron") {
            "Which meshes are drawn at which level of detail. Generated; CC0."
        } else if name.ends_with(".shapes.ron") {
            "Which morph targets are the ARKit expressions, and which of the fifty-two this \
             character has nothing for. Generated; CC0."
        } else if name.ends_with(".cloth.ron") {
            "How the simulated parts of the outfit behave. Generated; CC0."
        } else if name.ends_with(".ragdoll.ron") {
            "The ragdoll, generated from the skeleton and the body's own bounds. CC0."
        } else if name.ends_with(".retarget.ron") {
            "Which joint plays which humanoid role, so the character can play any free clip. \
             Generated; CC0."
        } else if name.ends_with(".rig.ron") {
            "The IK chains and look-at chains the skeleton's names suggest. Generated; CC0."
        } else if name.ends_with(".ackhair") {
            "A groom of guide strands, grown on this character's own scalp. Generated; CC0."
        } else if name.ends_with(".character.ron") {
            "The character file: what all of the above adds up to. Generated; CC0."
        } else if name.ends_with(".material.ron") {
            "How a face is shaded: skin, an eye or teeth, rather than metallic-roughness plastic. Generated; CC0."
        } else if name.ends_with(".creator.ron") {
            "The recipe this character was baked from, so the creator can reopen it. Generated; CC0."
        } else if name.ends_with(".png") {
            "A generated texture map: skin colour, occlusion and roughness, pores, or the eye. CC0."
        } else if name.ends_with(".glb") {
            "A binary glTF: meshes, skeleton, morph targets and embedded textures, all \
             generated. CC0."
        } else {
            "This file."
        }
    };
    for name in baked.all().keys() {
        text.push_str(&format!("| `{name}` | {} |\n", describe(name)));
    }
    text.push_str("| `LICENSES.md` | This file. |\n");
    text.push_str(
        "\n## The base it was made from\n\n\
         `content/humans` ships a base this engine generates, for the same reason: it is ours \
         to give away. MakeHuman's and Blender Studio's CC0 base meshes make fine bases too and \
         are **not** in this repository; `ackee_character::makehuman_import` reads them off \
         your own disk. MakeHuman's application code is AGPL-3.0 and MPFB's is GPL, and none of \
         either was read or used to build any of this.\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{HumanPack, PackOptions};
    use crate::recipe::HairChoice;
    use std::path::Path;

    fn pack() -> HumanPack {
        HumanPack::generate(&PackOptions::coarse())
    }

    fn recipe() -> CharacterRecipe {
        CharacterRecipe {
            name: "Ada".into(),
            sliders: BTreeMap::from([
                ("height".into(), 0.4),
                ("weight".into(), -0.3),
                ("jawWidth".into(), 0.6),
            ]),
            hair: Some(HairChoice {
                groom: "bob".into(),
                ..Default::default()
            }),
            outfits: vec!["dress".into()],
            ..Default::default()
        }
    }

    #[test]
    fn two_bakes_of_one_recipe_are_the_same_bytes() {
        let pack = pack();
        let options = BakeOptions::small();
        let first = bake(&pack.base, &recipe(), &pack, &options).unwrap();
        let second = bake(&pack.base, &recipe(), &pack, &options).unwrap();
        assert_eq!(first.glb, second.glb);
        assert_eq!(
            first.files.keys().collect::<Vec<_>>(),
            second.files.keys().collect::<Vec<_>>()
        );
        for (name, bytes) in &first.files {
            assert_eq!(bytes, &second.files[name], "`{name}` differs between bakes");
        }
    }

    #[test]
    fn a_baked_character_names_everything_a_character_needs() {
        let pack = pack();
        let baked = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let names: Vec<&str> = baked.files.keys().map(String::as_str).collect();
        for wanted in [
            "Ada.lods.ron",
            "Ada.shapes.ron",
            "Ada.cloth.ron",
            "Ada.ragdoll.ron",
            "Ada.retarget.ron",
            "Ada.rig.ron",
            "Ada.character.ron",
            "Ada.bob.ackhair",
            "Ada.brows.ackhair",
            "Ada.lashes.ackhair",
            "Ada.creator.ron",
            "Ada.Skin.material.ron",
            "Ada.Eyes.material.ron",
            "Ada.Teeth.material.ron",
            "Ada_skin_base_colour.png",
            "Ada_skin_occlusion_roughness.png",
            "Ada_skin_pores.png",
            "Ada_eye.png",
            "Ada_lod1.glb",
            "LICENSES.md",
        ] {
            assert!(
                names.contains(&wanted),
                "`{wanted}` was not written: {names:?}"
            );
        }
        let asset = CharacterAsset::parse(
            std::str::from_utf8(&baked.files["Ada.character.ron"]).unwrap(),
            Path::new("Ada.character.ron"),
        )
        .unwrap();
        assert_eq!(asset.model, "Ada.glb");
        assert_eq!(asset.lods.len(), 1);
        assert_eq!(asset.hair.len(), 3);
        // A bake says whether each groom swings rather than leaving the engine to guess it from
        // the file's name, and writes nothing into `material`, which is reserved and unread.
        for groom in &asset.hair {
            assert_eq!(groom.material, None, "`{}` names a material", groom.groom);
            let swings = !(groom.groom.contains("brows") || groom.groom.contains("lashes"));
            assert_eq!(
                groom.simulate,
                Some(swings),
                "`{}` says whether it swings",
                groom.groom
            );
        }
        assert_eq!(asset.cloth, ["Ada.cloth.ron"]);
        assert!(asset.ragdoll.is_some() && asset.rig.is_some() && asset.retarget.is_some());
        // The recipe is named so the creator can reopen the character; the cook leaves it out
        // of the pack, which is why it is not one of the references.
        assert_eq!(asset.recipe.as_deref(), Some("Ada.creator.ron"));
        assert!(!asset.references().contains(&"Ada.creator.ron"));
        assert_eq!(
            CharacterRecipe::parse(
                std::str::from_utf8(&baked.files["Ada.creator.ron"]).unwrap(),
                Path::new("Ada.creator.ron"),
            )
            .unwrap(),
            recipe()
        );
        let licences = String::from_utf8(baked.files["LICENSES.md"].clone()).unwrap();
        assert!(licences.contains("CC0"));
        assert!(licences.contains("AGPL-3.0"));
        assert!(licences.contains("Ada.glb"));
        // The shapes side-car reports the nine the base cannot make.
        let shapes: ShapesSidecar =
            ron::from_str(std::str::from_utf8(&baked.files["Ada.shapes.ron"]).unwrap()).unwrap();
        assert_eq!(shapes.missing.len() + shapes.shapes.len(), 52);
        assert!(shapes.missing.contains(&"tongueOut".to_owned()));
    }

    /// Phase 57h: with `level_maps`, each level of detail wears normal maps baked from the
    /// full-detail mesh onto its own UVs, the same bytes twice; without, a level is what it
    /// was.
    #[test]
    fn levels_of_detail_wear_normal_maps_baked_from_the_full_mesh() {
        let pack = pack();
        let plain = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let options = BakeOptions {
            level_maps: 64,
            ..BakeOptions::small()
        };
        let baked = bake(&pack.base, &recipe(), &pack, &options).unwrap();
        assert_eq!(
            plain.glb, baked.glb,
            "the full-detail character is unchanged"
        );
        let lod = |b: &BakedCharacter| {
            ackee_asset::load_gltf_slice(Path::new("Ada_lod1.glb"), &b.files["Ada_lod1.glb"])
                .unwrap()
        };
        let (before, after) = (lod(&plain), lod(&baked));
        assert!(after.images.len() > before.images.len());
        for primitive in after.primitives.iter().filter(|p| !p.mesh.uvs.is_empty()) {
            let material = &after.materials[primitive.material.unwrap()];
            let image = after.images[material.normal_texture.as_ref().unwrap().image].image();
            assert_eq!((image.width, image.height), (64, 64));
        }
        // What the simplifier moved shows in the maps: not every texel is flat.
        let body = &after.primitives[0];
        let map = after.images[after.materials[body.material.unwrap()]
            .normal_texture
            .as_ref()
            .unwrap()
            .image]
            .image();
        let bent = map
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|t| t[0].abs_diff(128) > 3 || t[1].abs_diff(128) > 3)
            .count();
        assert!(bent > 0, "the level's normal map is not flat");
        let again = bake(&pack.base, &recipe(), &pack, &options).unwrap();
        assert!(
            again.files["Ada_lod1.glb"] == baked.files["Ada_lod1.glb"],
            "byte-identical"
        );
    }

    #[test]
    fn the_baked_gltf_imports_with_its_skeleton_shapes_and_clips_intact() {
        let pack = pack();
        let baked = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let model = ackee_asset::load_gltf_slice(Path::new("Ada.glb"), &baked.glb).unwrap();
        // Five primitives of the generated base, whose head is a primitive already and so is
        // not cut a second time, and the dress's two pieces.
        assert_eq!(model.primitives.len(), 7);
        assert!(
            model
                .primitives
                .iter()
                .any(|p| p.name.as_deref() == Some(HEAD_PRIMITIVE)),
            "the head is a primitive of its own"
        );
        assert_eq!(model.morph_names.len(), 52);
        assert!(
            model
                .morph_names
                .iter()
                .all(|n| ARKIT_SHAPES.contains(&n.as_str()))
        );
        let skeleton = model.skeleton.as_ref().unwrap();
        assert_eq!(skeleton.joints.len(), crate::figure::JOINTS);
        assert!(skeleton.joint_index("leftHand").is_some());
        // The walk came through and plays: a sixth of the way in the legs have swung and the
        // skeleton is somewhere the rest pose is not. (Halfway between the first two keys the
        // legs pass through the rest pose, which is what a walk does.)
        let walk = model
            .animations
            .iter()
            .find(|clip| clip.name == "Walk")
            .expect("the base's walk clip");
        let mut pose = skeleton.rest_pose();
        walk.sample(0.15, &mut pose);
        let palette = skeleton.palette(&pose);
        let moved = palette
            .iter()
            .filter(|matrix| !matrix.abs_diff_eq(glam::Mat4::IDENTITY, 1e-4))
            .count();
        assert!(moved >= 8, "the walk moved {moved} joints");
        let thigh = skeleton.joint_index("leftUpperLeg").unwrap();
        assert_ne!(pose[thigh].rotation, skeleton.joints[thigh].rest.rotation);
        // The four skin maps and the weave's two. The head's four belong to a head the bake
        // cut itself, which `head.rs` tests on a mesh of its own.
        assert_eq!(model.images.len(), 6);
        assert_eq!(
            model.copyright.as_deref(),
            Some("Generated by Ackee Engine's character creator; CC0")
        );
        // The dress came through as two primitives: a bodice that only follows the skin, and
        // the skirt with its cloth paint in glTF's `_CLOTH` attribute, which is where the
        // side-car reference says a painted mesh carries it -- and its second UV set carries
        // the repeat the weave is tiled at, which is what a second UV set is for.
        let primitive = |name: &str| {
            model
                .primitives
                .iter()
                .find(|p| p.name.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("the bake writes `{name}`"))
        };
        let bodice = primitive("dress");
        assert!(bodice.mesh.cloth.is_empty(), "the bodice is skinned");
        assert!(bodice.mesh.is_skinned());
        let skirt = primitive(crate::outfit::SKIRT);
        assert_eq!(skirt.mesh.cloth.len(), skirt.mesh.positions.len());
        assert!(skirt.mesh.cloth.iter().any(|&weight| weight > 0.5));
        assert!(skirt.mesh.cloth.contains(&0.0), "the waist is pinned");
        assert_eq!(skirt.mesh.uvs1.len(), skirt.mesh.positions.len());
        assert!(skirt.mesh.is_skinned());
        // And the side-car names the skirt, which is the mesh that simulates.
        let sidecar: ClothSidecar =
            ron::from_str(std::str::from_utf8(&baked.files["Ada.cloth.ron"]).unwrap()).unwrap();
        assert_eq!(
            sidecar
                .regions
                .iter()
                .map(|r| r.mesh.as_str())
                .collect::<Vec<_>>(),
            [crate::outfit::SKIRT]
        );

        // The level of detail is smaller and still carries the shapes and the skeleton.
        let lod =
            ackee_asset::load_gltf_slice(Path::new("Ada_lod1.glb"), &baked.files["Ada_lod1.glb"])
                .unwrap();
        let triangles = |model: &ModelData| {
            model
                .primitives
                .iter()
                .map(|p| p.mesh.indices.len() / 3)
                .sum::<usize>()
        };
        assert!(triangles(&lod) < triangles(&model), "a level is smaller");
        assert_eq!(lod.morph_names.len(), 52);
        assert_eq!(
            lod.skeleton.as_ref().map(|s| s.joints.len()),
            Some(crate::figure::JOINTS)
        );
    }

    /// A face shaded as metallic-roughness reads as painted plastic however good the maps are,
    /// and glTF has no word for what it is instead. So the bake writes the word down: three
    /// material files, the maps they name beside them, and the character file saying which
    /// glTF material each one replaces.
    #[test]
    fn a_baked_character_is_shaded_as_skin_eyes_and_teeth_rather_than_plastic() {
        use ackee_scene::format::{MaterialDesc, MaterialTemplate};
        let pack = pack();
        let baked = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let asset = CharacterAsset::parse(
            std::str::from_utf8(&baked.files["Ada.character.ron"]).unwrap(),
            Path::new("Ada.character.ron"),
        )
        .unwrap();
        // By glTF material name, which is how a level of detail gets the same treatment
        // without naming anything of its own.
        assert_eq!(asset.materials["Skin"], "Ada.Skin.material.ron");
        assert_eq!(asset.materials["Eyes"], "Ada.Eyes.material.ron");
        assert_eq!(asset.materials["Teeth"], "Ada.Teeth.material.ron");
        let read = |name: &str| {
            MaterialDesc::parse(
                std::str::from_utf8(&baked.files[name]).unwrap(),
                Path::new(name),
            )
            .unwrap()
        };
        let skin = read("Ada.Skin.material.ron");
        assert_eq!(skin.template, MaterialTemplate::Skin);
        assert_eq!(skin.texture.as_deref(), Some("Ada_skin_base_colour.png"));
        assert_eq!(skin.micro_map.as_deref(), Some("Ada_skin_pores.png"));
        assert_eq!(
            skin.occlusion_map, skin.metallic_roughness_map,
            "occlusion in red and roughness in green is one image read twice"
        );
        assert_eq!(skin.skin.as_ref().unwrap().micro_tiling, 52.0);
        let eyes = read("Ada.Eyes.material.ron");
        assert_eq!(eyes.template, MaterialTemplate::Eye);
        assert_eq!(eyes.texture, eyes.region_map, "the sclera and the iris");
        assert_eq!(
            eyes.eye.as_ref().unwrap().iris_centre,
            crate::figure::IRIS_CENTRE
        );
        assert_eq!(
            read("Ada.Teeth.material.ron").template,
            MaterialTemplate::Teeth
        );
        // Every file a material names is beside it, so the cook can find them all.
        for material in ["Ada.Skin.material.ron", "Ada.Eyes.material.ron"] {
            for file in read(material).texture_files().into_iter().flatten() {
                assert!(baked.files.contains_key(file), "`{file}` was not written");
            }
        }
        // And the maps are the bytes the glb embedded, not a second encoding of them.
        let model = ackee_asset::load_gltf_slice(Path::new("Ada.glb"), &baked.glb).unwrap();
        assert_eq!(*model.images[0].image(), maps_of(&baked, "base_colour"));
    }

    /// The images a `.glb` carries and the loose PNGs beside it are one picture, so a
    /// character whose material files were deleted still looks like itself.
    fn maps_of(baked: &BakedCharacter, which: &str) -> ImageData {
        let name = format!("{}_skin_{which}.png", baked.stem);
        ackee_asset::decode_image(Path::new(&name), &baked.files[&name]).unwrap()
    }

    #[test]
    fn a_character_stands_on_the_ground_and_stays_inside_its_budget() {
        let pack = pack();
        let baked = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let model = ackee_asset::load_gltf_slice(Path::new("Ada.glb"), &baked.glb).unwrap();
        let lowest = model
            .primitives
            .iter()
            .flat_map(|p| p.mesh.positions.iter().map(|p| p[1]))
            .fold(f32::MAX, f32::min);
        assert!(lowest.abs() < 1e-3, "the feet are at {lowest}");
        let skeleton = model.skeleton.as_ref().unwrap();
        for matrix in skeleton.palette(&skeleton.rest_pose()) {
            assert!(matrix.abs_diff_eq(glam::Mat4::IDENTITY, 1e-3));
        }
        assert!(
            baked.total_bytes() < 8 * 1024 * 1024,
            "a coarse character is {} bytes",
            baked.total_bytes()
        );
    }

    #[test]
    fn a_recipe_the_pack_cannot_fill_is_refused_before_anything_is_baked() {
        let pack = pack();
        let mut recipe = recipe();
        recipe.sliders.insert("height".into(), 2.0);
        let error = bake(&pack.base, &recipe, &pack, &BakeOptions::small()).unwrap_err();
        assert!(error.to_string().contains("height"), "{error}");
    }

    #[test]
    fn a_level_of_detail_side_car_reads_the_way_the_reference_writes_it() {
        let pack = pack();
        let baked = bake(&pack.base, &recipe(), &pack, &BakeOptions::small()).unwrap();
        let text = String::from_utf8(baked.files["Ada.lods.ron"].clone()).unwrap();
        assert!(text.contains("(level: 0, meshes: ["), "{text}");
        assert!(text.contains("screen_height: 1.0"), "{text}");
        assert!(text.contains("\"Body_LOD1\""), "{text}");
    }
}

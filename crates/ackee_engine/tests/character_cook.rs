//! What the cook does with a character: the `[cook]` settings, and everything a character file
//! names ending up in the pack.
//!
//! A character is the one asset that is not one file. It is a model, its levels of detail, a
//! ragdoll, a rig, a retarget profile, grooms of strand hair, side-cars for the shapes, the
//! levels and the cloth, and the materials its primitives wear — and a game that names the
//! character has to get all of them or it gets a person with no hair and plastic skin. The last
//! test here bakes a character, cooks it, mounts the pack and spawns the character out of it,
//! because that is the only way to find out.

use std::path::{Path, PathBuf};

use ackee_asset::animation::{AnimationClip, Channel, Keyframes};
use ackee_engine::animation::Animator;
use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::vfs;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/character-cook")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A figure with a clip baked at every frame of a second: a hundred and twenty keys down one
/// joint, most of which say what linear interpolation would have said anyway.
fn model_with_a_baked_clip() -> ackee_asset::ModelData {
    let mut model =
        ackee_asset::test_human::test_human(ackee_asset::test_human::TestHumanOptions {
            joints: 150,
            segments: 3,
            ..Default::default()
        });
    let count = 120;
    let times: Vec<f32> = (0..count).map(|k| k as f32 / (count - 1) as f32).collect();
    // A single slow swing, sampled far more finely than it needs to be. The rotation is a
    // smooth function of time, so the reducer can throw most of these away and rebuild them.
    let values: Vec<Quat> = times
        .iter()
        .map(|t| Quat::from_rotation_x((t * 40.0 - 20.0).to_radians()))
        .collect();
    model.animations = vec![AnimationClip {
        name: "Swing".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: 1,
            times,
            values: Keyframes::Rotation(values),
            step: false,
        }],
        morph_channels: Vec::new(),
    }];
    model
}

/// Cooks one directory and returns the report plus the cooked bytes of `name`.
fn cook_one(dir: &Path, name: &str, options: CookOptions) -> (u64, Vec<u8>) {
    let pack = dir.join("out.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: dir.to_owned(),
            ..options
        },
        &pack,
    )
    .unwrap();
    let cooked = report
        .files
        .iter()
        .find(|file| file.name == name)
        .unwrap_or_else(|| panic!("`{name}` was not cooked"))
        .cooked_size;
    let bytes = vfs::Pack::open(&pack)
        .unwrap()
        .read(name)
        .unwrap_or_else(|e| panic!("`{name}` is not in the pack: {e}"))
        .unwrap_or_else(|| panic!("`{name}` is not in the pack"));
    (cooked, bytes)
}

/// With both settings off the cook is a format change and nothing else: the model that comes
/// out is the model the importer read, encoded. That is what makes `ackee parity` able to
/// compare a packaged run against a loose-file run byte for byte.
#[test]
fn with_quantizing_and_compression_off_a_model_cooks_to_what_the_importer_read() {
    let dir = scratch("untouched");
    let glb = ackee_asset::test_human::test_human_glb(Default::default());
    std::fs::write(dir.join("human.glb"), &glb).unwrap();

    let (_, cooked) = cook_one(
        &dir,
        "human.glb",
        CookOptions {
            compress_textures: false,
            quantize_meshes: false,
            compress_animations: false,
            ..Default::default()
        },
    );
    // The importer's own model, with the one thing the cook always does to a model -- its
    // embedded images become cooked textures, which is the format change the pack exists for.
    let mut expected = ackee_asset::load_gltf_slice(Path::new("human.glb"), &glb).unwrap();
    ackee_asset::cooked::cook_model_textures(&mut expected, false);
    assert_eq!(cooked, ackee_asset::cooked::encode_model(&expected));
}

/// Lossy, and off by default for that reason. On, it earns its keep.
#[test]
fn compressing_animations_makes_a_baked_clip_smaller_and_still_plays_it() {
    let model = model_with_a_baked_clip();
    let glb = ackee_asset::export_glb(&model);
    let original = &model.animations[0];

    let loose = scratch("clip-loose");
    std::fs::write(loose.join("human.glb"), &glb).unwrap();
    let (plain_size, _) = cook_one(
        &loose,
        "human.glb",
        CookOptions {
            compress_textures: false,
            compress_animations: false,
            ..Default::default()
        },
    );

    let tight = scratch("clip-tight");
    std::fs::write(tight.join("human.glb"), &glb).unwrap();
    let (small_size, bytes) = cook_one(
        &tight,
        "human.glb",
        CookOptions {
            compress_textures: false,
            compress_animations: true,
            ..Default::default()
        },
    );
    assert!(
        small_size < plain_size,
        "{small_size} bytes against {plain_size}"
    );

    // And it still plays. The tolerance the cook uses is a twentieth of a degree, which is
    // below what anyone sees on a character a metre away; this asks for a tenth, to leave room
    // for the two ends of the rebuild rather than to weaken the claim.
    let cooked = ackee_asset::cooked::decode_model(&bytes).unwrap();
    let clip = &cooked.animations[0];
    assert!(
        clip.channels[0].times.len() < original.channels[0].times.len(),
        "keys were dropped"
    );
    let skeleton = model.skeleton.as_ref().unwrap();
    for step in 0..=100 {
        let time = step as f32 / 100.0;
        let (mut wanted, mut got) = (skeleton.rest_pose(), skeleton.rest_pose());
        original.sample(time, &mut wanted);
        clip.sample(time, &mut got);
        for (joint, (a, b)) in wanted.iter().zip(&got).enumerate() {
            let degrees = a.rotation.angle_between(b.rotation).to_degrees();
            assert!(
                degrees < 0.1,
                "joint {joint} is {degrees} degrees out at {time}"
            );
        }
    }
}

/// A baked character, cooked and then spawned out of the pack it was cooked into.
///
/// Every file the character names has to be in there -- the grooms are binary and the side-cars
/// are RON, and until this milestone the cook packed neither -- and the recipe it was baked from
/// has to be left out, because a recipe is what a character was made from rather than part of
/// one and a shipped game never opens it.
#[test]
fn a_baked_character_cooks_whole_and_spawns_out_of_the_pack() {
    use ackee_character::bake::{BakeOptions, bake};
    use ackee_character::pack::{HumanPack, PackOptions};
    use ackee_character::recipe::{CharacterRecipe, HairChoice};

    // At the asset root: a `*.character.ron` and a `*.material.ron` name their files relative
    // to the asset directory, and a baked character names its own by their bare names, so the
    // group it writes is a group that belongs at the root.
    let dir = scratch("baked");
    let human = HumanPack::generate(&PackOptions::coarse());
    let recipe = CharacterRecipe {
        name: "Ada".into(),
        hair: Some(HairChoice {
            groom: "bob".into(),
            ..Default::default()
        }),
        outfits: vec!["dress".into()],
        ..Default::default()
    };
    let baked = bake(&human.base, &recipe, &human, &BakeOptions::small()).unwrap();
    baked.write(&dir).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(
            name: Some("Ada"),
            character: Some((asset: "Ada.character.ron")),
        )])"#,
    )
    .unwrap();

    let pack_path = dir.join("game.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: dir.clone(),
            scene: Some(dir.join("level.ron")),
            compress_textures: false,
            ..Default::default()
        },
        &pack_path,
    )
    .unwrap();
    let packed: Vec<&str> = report.files.iter().map(|f| f.name.as_str()).collect();
    for wanted in [
        "Ada.glb",
        "Ada_lod1.glb",
        "Ada.character.ron",
        "Ada.rig.ron",
        "Ada.retarget.ron",
        "Ada.ragdoll.ron",
        "Ada.shapes.ron",
        "Ada.lods.ron",
        "Ada.cloth.ron",
        "Ada.bob.ackhair",
        "Ada.brows.ackhair",
        "Ada.lashes.ackhair",
        "Ada.Skin.material.ron",
        "Ada_skin_base_colour.png",
    ] {
        assert!(packed.contains(&wanted), "`{wanted}` is not in the pack");
    }
    assert_eq!(report.count(CookKind::Groom), 3);
    assert_eq!(report.count(CookKind::CharacterSidecar), 3);
    assert!(
        !packed.contains(&"Ada.creator.ron"),
        "the recipe is an authoring file and stays out of the pack"
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|(name, why)| name.ends_with("Ada.creator.ron") && why.contains("authoring")),
        "and the report says why: {:?}",
        report.skipped
    );

    // Now spawn it out of the pack, with no loose files anywhere near it.
    let mount = dir.join("mounted");
    assert!(!mount.exists());
    vfs::mount(&mount, vfs::Pack::open(&pack_path).unwrap());
    let text = vfs::read_to_string(mount.join("level.ron")).unwrap();
    let scene = SceneFile::parse(&text, &mount.join("level.ron")).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, &mount).unwrap();
    let (entity, _) = world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, name)| name.0 == "Ada")
        .expect("Ada is in the world");
    let character = world
        .get::<ackee_engine::characters::Character>(entity)
        .expect("she is a character");
    assert_eq!(character.asset.materials.len(), 3);
    assert!(
        world.get::<Animator>(entity).is_some(),
        "she has a skeleton"
    );
}

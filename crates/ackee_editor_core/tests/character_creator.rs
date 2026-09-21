//! The character creator without a window: the pack, the sliders with their ranges and their
//! undo history, the preview, and the bake that lands at the asset root and can be placed in
//! the scene.

use std::path::{Path, PathBuf};

use ackee_character::bake::BakeOptions;
use ackee_character::pack::{HumanPack, PackOptions};
use ackee_editor_core::character_creator::CreatorSession;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A scratch project with a coarse pack in its own `content/humans` and an empty scene.
///
/// The pack is generated rather than copied: a coarse one is small enough to build inside a
/// test, and generating it is what proves the creator works on any pack rather than on the
/// bytes that happen to be committed.
fn stage(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/creator").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pack = HumanPack::generate(&PackOptions::coarse());
    pack.write(&dir.join("content/humans")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), mesh: Some(Cube)),
])"#,
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
    )
    .unwrap()
}

fn creator(dir: &Path) -> CreatorSession {
    CreatorSession::new(dir, None).unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn the_creator_finds_the_projects_own_pack_and_lists_its_sliders() {
    let dir = stage("pack");
    let session = creator(&dir);
    assert_eq!(session.pack_root(), dir.join("content/humans"));
    let groups = session.slider_groups();
    assert!(!groups.is_empty(), "the pack has slider groups");
    let sliders: usize = groups.iter().map(|group| group.sliders.len()).sum();
    assert_eq!(sliders, session.pack().index.sliders.len());
    assert!(groups.iter().any(|group| group.label == "Body"));
    assert!(groups.iter().any(|group| group.label == "Face"));
    // Every slider of the pack has a value, whether the recipe mentions it or not.
    assert_eq!(session.slider_values().len(), sliders);
    assert!(session.slider_values().values().all(|&value| value == 0.0));

    // A directory with no pack in it says where it looked.
    let empty = root().join("target/ackee-test-scratch/creator/nowhere");
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).unwrap();
    // Walking up from a scratch directory reaches the repository's own pack, so the failure
    // is only visible somewhere with nothing above it: the message is what is tested.
    let message =
        ackee_editor_core::character_creator::find_pack(Path::new("/nowhere/at/all"), None)
            .unwrap_err();
    assert!(message.contains("pack.ron"), "{message}");
    assert!(message.contains("ACKEE_HUMAN_PACK"), "{message}");
}

#[test]
fn every_slider_stays_inside_its_range_and_a_refusal_names_it() {
    let dir = stage("slider_range");
    let mut session = creator(&dir);
    let entry = session.pack().index.sliders[0].clone();

    // Both ends are allowed.
    session.set_slider(&entry.name, entry.minimum).unwrap();
    session.set_slider(&entry.name, entry.maximum).unwrap();

    // A hair over is not, and the message names the slider and its range.
    let message = session
        .set_slider(&entry.name, entry.maximum + 0.5)
        .unwrap_err();
    assert!(message.contains(&entry.name), "{message}");
    assert!(message.contains("range"), "{message}");
    assert_eq!(
        session.recipe().sliders.get(&entry.name).copied(),
        Some(entry.maximum),
        "a refused set leaves the recipe where it was"
    );

    // A slider the base has not got is refused by name too.
    let message = session.set_slider("noseHeight2", 0.1).unwrap_err();
    assert!(message.contains("noseHeight2"), "{message}");

    // And every slider of the pack accepts both its ends, one after another.
    for entry in session.pack().index.sliders.clone() {
        for value in [entry.minimum, 0.0, entry.maximum] {
            session
                .set_slider(&entry.name, value)
                .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
        }
    }
    assert!(session.validate().is_ok());
}

#[test]
fn slider_edits_undo_and_redo_in_the_creators_own_history() {
    let dir = stage("slider_undo");
    let mut session = creator(&dir);
    let name = session.pack().index.sliders[0].name.clone();

    session.set_slider(&name, 0.5).unwrap();
    session.end_interaction();
    session.set_slider(&name, -0.25).unwrap();
    session.end_interaction();
    assert_eq!(session.recipe().sliders[&name], -0.25);
    assert!(session.is_dirty());
    assert_eq!(session.history().undo_label(), Some("Slider"));

    assert!(session.undo());
    assert_eq!(session.recipe().sliders[&name], 0.5);
    assert!(session.undo());
    assert!(!session.recipe().sliders.contains_key(&name));
    assert!(!session.undo(), "nothing left to undo");

    assert!(session.redo());
    assert_eq!(session.recipe().sliders[&name], 0.5);
    assert!(session.redo());
    assert_eq!(session.recipe().sliders[&name], -0.25);

    // A drag is one step: the frames of it merge until the interaction ends.
    session.end_interaction();
    let before = session.history().undo_labels().count();
    for step in 0..5 {
        session.set_slider(&name, step as f32 * 0.1).unwrap();
    }
    assert_eq!(
        session.history().undo_labels().count(),
        before + 1,
        "one drag is one undo step"
    );
}

#[test]
fn the_preview_wears_what_the_recipe_chose() {
    let dir = stage("preview");
    let mut session = creator(&dir);
    let bare = session.preview().unwrap();
    let outfit = session.pack().outfit_names()[0].clone();
    session.set_outfits(std::slice::from_ref(&outfit)).unwrap();
    let dressed = session.preview().unwrap();

    assert!(
        dressed.primitives.len() > bare.primitives.len(),
        "the outfit is a primitive of its own: {} -> {}",
        bare.primitives.len(),
        dressed.primitives.len()
    );
    assert!(
        dressed
            .primitives
            .iter()
            .any(|primitive| primitive.name.as_deref() == Some(outfit.as_str()))
    );
    // The sliders have been spent and the expressions carry on, so the preview is
    // something a face performance could play on.
    assert!(!dressed.morph_names.is_empty());
    assert!(dressed.skeleton.is_some());

    // The grooms are the ones every character wears plus the chosen one.
    let always = session.grooms().len();
    let groom = session.pack().groom_names()[0].clone();
    session.set_hair(Some(&groom), None, None).unwrap();
    assert_eq!(session.grooms().len(), always + 1);
    session.set_hair(None, None, None).unwrap();
    assert_eq!(session.grooms().len(), always);
}

#[test]
fn two_bakes_of_one_recipe_write_the_same_bytes() {
    let dir = stage("bake_identical");
    let mut session = creator(&dir);
    session.set_name("Ada").unwrap();
    let slider = session.pack().index.sliders[0].name.clone();
    session.set_slider(&slider, 0.4).unwrap();
    session
        .set_outfits(&[session.pack().outfit_names()[0].clone()])
        .unwrap();
    session
        .set_hair(Some(&session.pack().groom_names()[0].clone()), None, None)
        .unwrap();

    let options = BakeOptions::small();
    let first = session.bake(&options).unwrap();
    let second = session.bake(&options).unwrap();
    assert_eq!(first.stem, "Ada");
    assert_eq!(first, second, "a bake is a pure function of the recipe");

    // And so is a bake through a second session on the same pack.
    let again = creator(&dir);
    let mut again = again;
    again.set_name("Ada").unwrap();
    again.set_slider(&slider, 0.4).unwrap();
    again
        .set_outfits(&[again.pack().outfit_names()[0].clone()])
        .unwrap();
    again
        .set_hair(Some(&again.pack().groom_names()[0].clone()), None, None)
        .unwrap();
    assert_eq!(again.bake(&options).unwrap(), first);
}

#[test]
fn a_bake_lands_at_the_asset_root_and_nowhere_else() {
    let dir = stage("bake_target");
    let mut editor = open(&dir);
    let mut session = creator(&dir);
    session.set_name("Bee").unwrap();
    let baked = session.bake(&BakeOptions::small()).unwrap();

    let message = editor
        .write_bake(&baked, Some(&dir.join("characters")), None)
        .unwrap_err();
    assert!(message.contains("asset root"), "{message}");
    assert!(message.contains("bare names"), "{message}");
    assert!(!dir.join("characters").exists());

    let outcome = editor.write_bake(&baked, Some(&dir), None).unwrap();
    assert_eq!(outcome.stem, "Bee");
    assert_eq!(outcome.character, "Bee.character.ron");
    assert!(dir.join("Bee.character.ron").is_file());
    assert!(dir.join("Bee.glb").is_file());
    assert!(dir.join("LICENSES.md").is_file());
    assert!(outcome.files.contains(&PathBuf::from("Bee.glb")));
    assert!(outcome.bytes > 0);
    assert_eq!(outcome.entity, None);
}

#[test]
fn a_baked_character_placed_in_the_scene_spawns_and_plays_the_bases_walk() {
    let dir = stage("bake_place");
    let mut editor = open(&dir);
    let mut session = creator(&dir);
    session.set_name("Cass").unwrap();
    let baked = session.bake(&BakeOptions::small()).unwrap();

    let outcome = editor.write_bake(&baked, None, Some("Cass")).unwrap();
    let entity = outcome.entity.expect("the character was placed");
    assert_eq!(editor.history().undo_label(), Some("Place character"));

    // It is in the document, wearing the character file.
    let desc = editor.description(entity).unwrap();
    assert_eq!(
        desc.character.as_ref().map(|c| c.asset.as_str()),
        Some("Cass.character.ron")
    );
    assert_eq!(desc.name.as_deref(), Some("Cass"));

    // And it spawned: headless, the animator is on it, playing the base's first clip.
    let animator = editor
        .world()
        .get::<ackee_engine::animation::Animator>(entity)
        .expect("a skinned character gets an animator");
    assert_eq!(animator.current(), Some("Walk"));
    assert!(animator.playing);
    assert!(
        animator.skeleton().joints.len() > 10,
        "the baked character's skeleton came with it"
    );

    // Undo takes the entity out again; the files stay, as they do for any other asset.
    editor.undo().unwrap();
    assert!(editor.hierarchy().iter().all(|row| row.label != "Cass"));
    assert!(dir.join("Cass.character.ron").is_file());
}

#[test]
fn a_recipe_is_saved_and_opened_again() {
    let dir = stage("recipe_file");
    let mut session = creator(&dir);
    session.set_name("Dee").unwrap();
    let slider = session.pack().index.sliders[0].name.clone();
    session.set_slider(&slider, -0.6).unwrap();
    assert!(session.is_dirty());

    let path = dir.join("Dee.creator.ron");
    assert_eq!(session.save(Some(&path)).unwrap(), path);
    assert!(!session.is_dirty(), "saving settles the history");

    let (reopened, complaint) = CreatorSession::open(&dir, None, &path).unwrap();
    assert_eq!(complaint, None);
    assert_eq!(reopened.recipe(), session.recipe());
    assert!(!reopened.is_dirty());

    // A recipe the pack cannot make is still opened, with the complaint beside it, so it
    // can be fixed rather than being a file the editor refuses to show.
    std::fs::write(
        dir.join("broken.creator.ron"),
        "(name: \"Broken\", outfits: [\"spacesuit\"])",
    )
    .unwrap();
    let (_, complaint) = CreatorSession::open(&dir, None, &dir.join("broken.creator.ron")).unwrap();
    let complaint = complaint.expect("the pack has no spacesuit");
    assert!(complaint.contains("spacesuit"), "{complaint}");
}

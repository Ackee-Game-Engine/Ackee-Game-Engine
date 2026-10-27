//! The Animator's Desk through the headless editor (Phase 80): a character's windows and
//! curves edited as undo steps (drags merged into one), a montage's sections, a chain map
//! proposed between two models, and a take baked into a clip a character can play.

use std::path::{Path, PathBuf};

use ackee_editor_core::animators::{ClipTimeline, load_rig};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::anim::{Control, Take};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::World;
use ackee_engine::scene::character::{CharacterAsset, NotifyStateDesc};

fn project(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/editor-animators")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let assets = dir.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    let model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let glb = export_glb(&model);
    std::fs::write(assets.join("models/human.glb"), &glb).unwrap();
    std::fs::write(assets.join("models/twin.glb"), &glb).unwrap();
    std::fs::write(
        assets.join("hero.character.ron"),
        "(model: \"models/human.glb\")",
    )
    .unwrap();
    std::fs::write(assets.join("level.ron"), "(entities: [])").unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"animators\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\n",
    )
    .unwrap();
    dir
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.to_owned()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn windows(path: &Path) -> Vec<(f32, f32)> {
    let asset = CharacterAsset::load(path).unwrap();
    ClipTimeline::of(&asset, "Walk", 1.0)
        .windows
        .into_iter()
        .map(|(b, e, _)| (b, e))
        .collect()
}

#[test]
fn windows_are_added_dragged_as_one_step_and_undone() {
    let dir = project("windows");
    let mut editor = open(&dir);
    let path = editor.asset_root().join("hero.character.ron");
    editor
        .edit_character_file(&path, "Add Notify State", None, |a| {
            a.notify_states
                .entry("Walk".into())
                .or_default()
                .push(NotifyStateDesc {
                    name: "Hit".into(),
                    begin: 0.2,
                    end: 0.4,
                });
            Ok(())
        })
        .unwrap();
    assert_eq!(windows(&path), [(0.2, 0.4)]);
    // A drag: many changes, one merge key, one step.
    for step in 1..=5 {
        editor
            .edit_character_file(&path, "Move Notify State", Some("drag".into()), |a| {
                let s = &mut a.notify_states.get_mut("Walk").unwrap()[0];
                s.begin = 0.2 + 0.05 * step as f32;
                s.end = s.begin + 0.2;
                Ok(())
            })
            .unwrap();
    }
    let moved = windows(&path)[0];
    assert!((moved.0 - 0.45).abs() < 1e-5, "{moved:?}");
    editor.undo().unwrap();
    assert_eq!(windows(&path), [(0.2, 0.4)], "the drag undoes in one step");
    editor.undo().unwrap();
    assert!(windows(&path).is_empty());
    editor.redo().unwrap();
    assert_eq!(windows(&path), [(0.2, 0.4)]);

    // A change the file would not load with is refused, and nothing is written.
    let refused = editor.edit_character_file(&path, "Bad", None, |a| {
        a.notify_states.get_mut("Walk").unwrap()[0].end = 0.1;
        Ok(())
    });
    assert!(refused.is_err());
    assert_eq!(windows(&path), [(0.2, 0.4)]);
}

#[test]
fn a_montages_sections_are_kept_in_time_order() {
    let dir = project("montage");
    let mut editor = open(&dir);
    let path = editor.asset_root().join("punch.montage.ron");
    for (name, time) in [("Finish", 0.75), ("Start", 0.0), ("Second", 0.25)] {
        editor
            .edit_montage_file(&path, "Add Section", None, |m| {
                m.clip = "Punch".into();
                m.sections.push(ackee_engine::anim::MontageSection {
                    name: name.into(),
                    time,
                });
                Ok(())
            })
            .unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap();
    let montage = ackee_engine::anim::Montage::parse(&text, &path).unwrap();
    let names: Vec<&str> = montage.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Start", "Second", "Finish"]);
    editor.undo().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        ackee_engine::anim::Montage::parse(&text, &path)
            .unwrap()
            .sections
            .len(),
        2
    );
}

#[test]
fn a_chain_map_is_proposed_and_a_take_bakes_into_a_playable_clip() {
    let dir = project("bake");
    let mut editor = open(&dir);
    let assets = editor.asset_root().to_path_buf();
    let map = editor
        .propose_chain_map(
            &assets.join("models/human.glb"),
            &assets.join("models/twin.glb"),
        )
        .unwrap();
    assert_eq!(map.source_root, map.target_root);
    assert!(map.chains.iter().any(|c| c.ik));

    // A wave: the right upper arm raised over half a second, and the left hand reaching up.
    let mut take = Take {
        length: 0.5,
        ..Default::default()
    };
    let arm = Control::Joint("rightUpperArm".into());
    take.set_key(&arm, 0.0, Vec3::ZERO);
    take.set_key(&arm, 0.5, Vec3::new(0.0, 0.0, 1.2));
    take.set_key(
        &Control::Effector("left_hand".into()),
        0.5,
        Vec3::new(0.0, 0.2, 0.1),
    );
    let take_path = assets.join("wave.take.ron");
    editor
        .write_text_asset(&take_path, take.to_ron(), "Save Take", None)
        .unwrap();
    let out = assets.join("animations/wave.glb");
    let keys = editor
        .bake_take(&take_path, &assets.join("models/human.glb"), "Wave", &out)
        .unwrap();
    assert!(keys > 0);
    let (skeleton, clips) = load_rig(&out).unwrap();
    let wave = clips
        .iter()
        .find(|c| c.name == "Wave")
        .expect("the baked clip");
    assert!((wave.duration - 0.5).abs() < 1e-4);
    let mut pose = skeleton.rest_pose();
    wave.sample(0.5, &mut pose);
    let index = skeleton.joint_index("rightUpperArm").unwrap();
    let turned = skeleton.joints[index]
        .rest
        .rotation
        .angle_between(pose[index].rotation);
    assert!((turned - 1.2).abs() < 0.01, "the arm is raised: {turned}");

    // Played by a character through its animations list, like any other clip.
    editor
        .edit_character_file(&assets.join("hero.character.ron"), "Add Clips", None, |a| {
            a.animations.push("animations/wave.glb".into());
            Ok(())
        })
        .unwrap();
    let asset = CharacterAsset::load(&assets.join("hero.character.ron")).unwrap();
    assert_eq!(asset.animations, ["animations/wave.glb"]);
}

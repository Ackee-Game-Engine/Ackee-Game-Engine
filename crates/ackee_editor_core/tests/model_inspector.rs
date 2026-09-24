//! The model inspector and its preview, on the generated test human: what the model says
//! about itself, the pose at a scrubbed time, a morph target held over a clip, an outfit
//! variant, and the skeleton, socket, rig and hair gizmos.

use std::path::{Path, PathBuf};

use ackee_editor_core::gizmos::{CharacterGizmos, GizmoShape};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::animation::JointPose;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};
use ackee_engine::ecs::{Entity, World};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A scratch project holding the test human and a scene with it in.
fn stage(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/inspector")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(
        dir.join("models/human.glb"),
        test_human_glb(TestHumanOptions {
            joints: 150,
            segments: 6,
            ..Default::default()
        }),
    )
    .unwrap();
    std::fs::write(
        dir.join("human.character.ron"),
        "(model: \"models/human.glb\", sockets: [(name: \"weapon\", joint: \"rightHand\", \
         translation: (0.05, 0.0, 0.0))])",
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), mesh: Some(Cube)),
    (name: Some("Human"), mesh: Some(Gltf("models/human.glb"))),
    (name: Some("Guard"), character: Some((asset: "human.character.ron", variant: None))),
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

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

#[test]
fn the_inspection_says_what_the_model_holds() {
    let dir = stage("inspect");
    let mut editor = open(&dir);
    let inspection = editor.inspect_model("models/human.glb").unwrap();

    assert_eq!(inspection.model, "models/human.glb");
    assert_eq!(inspection.character, None);
    assert_eq!(inspection.report.joints, 150);
    assert_eq!(inspection.report.file, "models/human.glb");
    assert_eq!(inspection.joints.len(), 150);
    assert_eq!(inspection.joints[0].depth, 0, "parents first");
    assert!(inspection.joints.iter().any(|joint| joint.depth > 3));

    // The clips, with the one that keys morph weights picked out.
    assert!(inspection.clips.iter().any(|clip| clip.name == "Walk"));
    assert!(
        inspection.clips.iter().any(|clip| clip.morph_channels > 0),
        "a face performance keys shapes: {:?}",
        inspection.clips
    );
    assert!(inspection.clips.iter().all(|clip| clip.duration > 0.0));

    // The fifty-two shapes, the five materials over six primitives, and both outfits.
    assert_eq!(inspection.morphs.len(), 52);
    assert!(inspection.missing_arkit.is_empty());
    assert_eq!(inspection.primitives.len(), 6);
    assert!(
        inspection
            .primitives
            .iter()
            .any(|primitive| primitive.max_influences > 4),
        "the body carries eight influences"
    );
    assert_eq!(inspection.variants, vec!["Casual", "Formal"]);
    assert!(
        inspection
            .primitives
            .iter()
            .any(|primitive| !primitive.variant_materials.is_empty()),
        "the clothes wear a material per variant"
    );

    // A character file is followed to its model and brings its sockets with it.
    let through = editor.inspect_model("human.character.ron").unwrap();
    assert_eq!(through.model, "models/human.glb");
    assert_eq!(through.character.as_deref(), Some("human.character.ron"));
    let named = through
        .sockets
        .iter()
        .find(|socket| socket.name == "weapon")
        .expect("the character's socket");
    assert!(named.named);
    assert_eq!(named.joint, "rightHand");
    assert_eq!(named.translation, [0.05, 0.0, 0.0]);
    // The weightless joints are sockets too: the nodes the importer keeps to hang things on.
    assert!(
        through.sockets.iter().any(|socket| !socket.named),
        "the figure has joints nothing is skinned to"
    );

    // And an entity is inspected through whatever it draws.
    let guard = find(&editor, "Guard");
    assert_eq!(
        editor.inspect_entity(guard).unwrap().character.as_deref(),
        Some("human.character.ron")
    );
    let floor = find(&editor, "Floor");
    assert!(editor.inspect_entity(floor).is_err());
}

#[test]
fn scrubbing_poses_the_preview_where_the_clip_says() {
    let dir = stage("scrub");
    let mut editor = open(&dir);
    editor.open_preview("models/human.glb").unwrap();

    let state = editor
        .scrub_preview(Some("Walk"), Some(0.25), Some(false))
        .unwrap();
    assert_eq!(state.clip.as_deref(), Some("Walk"));
    assert!((state.time - 0.25).abs() < 1e-5);
    assert!(!state.playing);
    assert!(state.duration > 0.25);
    assert!(state.spawned);

    // The pose is the clip's own at that time, sampled straight from the asset.
    let model = ackee_engine::asset::load_gltf(dir.join("models/human.glb")).unwrap();
    let skeleton = model.skeleton.as_ref().unwrap();
    let clip = model
        .animations
        .iter()
        .find(|clip| clip.name == "Walk")
        .unwrap();
    let mut expected: Vec<JointPose> = skeleton.rest_pose();
    clip.sample(0.25, &mut expected);
    let posed = editor.preview_pose();
    assert_eq!(posed.len(), expected.len());
    for (joint, (got, want)) in posed.iter().zip(&expected).enumerate() {
        assert!(
            got.translation.abs_diff_eq(want.translation, 1e-4)
                && got.rotation.abs_diff_eq(want.rotation, 1e-4),
            "joint {joint}: {got:?} vs {want:?}"
        );
    }

    // Scrubbing backwards lands on the same pose it did going forwards.
    editor.scrub_preview(None, Some(0.6), None).unwrap();
    editor.scrub_preview(None, Some(0.25), None).unwrap();
    let again = editor.preview_pose();
    for (got, want) in again.iter().zip(&posed) {
        assert!(got.translation.abs_diff_eq(want.translation, 1e-5));
        assert!(got.rotation.abs_diff_eq(want.rotation, 1e-5));
    }

    // A clip the model has not got is refused by name.
    let message = editor
        .scrub_preview(Some("Moonwalk"), None, None)
        .unwrap_err();
    assert!(message.contains("Moonwalk"), "{message}");

    // Nothing of this is in the document.
    assert!(!editor.is_dirty());
    editor.close_preview();
    assert_eq!(editor.preview_state(), None);
    assert!(editor.preview_pose().is_empty());
}

#[test]
fn a_morph_override_reaches_the_weights_and_the_scene_stays_clean() {
    let dir = stage("morphs");
    let mut editor = open(&dir);
    editor.open_preview("models/human.glb").unwrap();
    editor
        .scrub_preview(Some("Walk"), Some(0.0), Some(false))
        .unwrap();

    let shape = ackee_engine::asset::face::ARKIT_SHAPES[0];
    editor.set_preview_morph(shape, Some(0.75)).unwrap();
    let weights = editor.preview_morph_weights();
    assert_eq!(weights.get(shape).copied(), Some(0.75));

    // It survives a scrub, which is what "over whatever the clip does" means.
    editor.scrub_preview(None, Some(0.4), None).unwrap();
    assert_eq!(
        editor.preview_morph_weights().get(shape).copied(),
        Some(0.75)
    );

    // Releasing it puts the clip back in charge.
    editor.set_preview_morph(shape, None).unwrap();
    assert_eq!(
        editor.preview_state().unwrap().morphs.get(shape).copied(),
        None
    );

    // A target the model has not got is refused by name and is not remembered.
    let message = editor
        .set_preview_morph("eyeballRoll", Some(1.0))
        .unwrap_err();
    assert!(message.contains("eyeballRoll"), "{message}");
    assert!(
        !editor
            .preview_state()
            .unwrap()
            .morphs
            .contains_key("eyeballRoll")
    );

    assert!(!editor.is_dirty(), "a preview never dirties the scene");
}

#[test]
fn a_variant_preview_does_not_dirty_the_scene() {
    let dir = stage("variants");
    let mut editor = open(&dir);
    let saved = std::fs::read_to_string(dir.join("level.ron")).unwrap();

    editor.open_preview("human.character.ron").unwrap();
    editor.set_preview_variant(Some("Formal")).unwrap();
    assert_eq!(
        editor.preview_state().unwrap().variant.as_deref(),
        Some("Formal")
    );
    assert!(!editor.is_dirty());

    // And on a scene entity: the live world is posed, the document is not touched.
    let guard = find(&editor, "Guard");
    editor.preview_on(guard).unwrap();
    assert!(!editor.preview_state().unwrap().spawned);
    editor.set_preview_variant(Some("Casual")).unwrap();
    assert_eq!(
        editor
            .description(guard)
            .unwrap()
            .character
            .unwrap()
            .variant,
        None,
        "the scene's own outfit is unchanged"
    );
    assert!(!editor.is_dirty());

    let message = editor.set_preview_variant(Some("Spacesuit")).unwrap_err();
    assert!(message.contains("Spacesuit"), "{message}");

    // The level on disk is byte for byte what it was.
    assert_eq!(
        std::fs::read_to_string(dir.join("level.ron")).unwrap(),
        saved
    );
}

#[test]
fn the_gizmos_draw_the_skeleton_its_sockets_and_its_chains() {
    let dir = stage("gizmos");
    let mut editor = open(&dir);
    let guard = find(&editor, "Guard");
    let floor = find(&editor, "Floor");

    // One line per bone (a joint to each of its children) and a three-line cross per joint.
    let lines = editor.skeleton_lines(guard, None);
    let model = ackee_engine::asset::load_gltf(dir.join("models/human.glb")).unwrap();
    let skeleton = model.skeleton.as_ref().unwrap();
    let bones = skeleton
        .joints
        .iter()
        .filter(|joint| joint.parent.is_some())
        .count();
    assert_eq!(
        lines.iter().filter(|l| l.shape == GizmoShape::Bone).count(),
        bones
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.shape == GizmoShape::Joint)
            .count(),
        skeleton.joints.len() * 3
    );
    // Every bone's ends are two joint origins, so no line is longer than the figure.
    assert!(lines.iter().all(|line| line.from.distance(line.to) < 2.0));

    // Picking a joint moves its own lines into the selected shape.
    let picked = skeleton.joint_index("head").expect("a head");
    let selected = editor.skeleton_lines(guard, Some(picked));
    let highlighted = selected
        .iter()
        .filter(|l| l.shape == GizmoShape::JointSelected)
        .count();
    assert!(highlighted >= 3, "at least the cross: {highlighted}");
    assert_eq!(
        selected.len(),
        lines.len(),
        "the same lines, differently marked"
    );

    // The character's named socket draws three axes on the joint it rides.
    let sockets = editor.socket_lines(guard);
    assert_eq!(sockets.len(), 3);
    assert!(sockets.iter().all(|l| l.shape == GizmoShape::SocketAxis));
    let origin = sockets[0].from;
    assert!(
        sockets.iter().all(|l| l.from.abs_diff_eq(origin, 1e-5)),
        "the three axes share an origin"
    );

    // The rig detected from the joint names has limb chains, poles and foot rays.
    let rig = editor.rig_lines(guard);
    assert!(rig.iter().any(|l| l.shape == GizmoShape::IkChain));
    assert!(rig.iter().any(|l| l.shape == GizmoShape::IkPole));
    assert!(
        rig.iter().any(|l| l.shape == GizmoShape::FootRay),
        "the detected rig has feet"
    );
    // No target is set, so nothing is being pulled anywhere.
    assert!(!rig.iter().any(|l| l.shape == GizmoShape::IkTarget));

    // An entity with no skeleton draws none of it.
    assert!(editor.skeleton_lines(floor, None).is_empty());
    assert!(editor.socket_lines(floor).is_empty());
    assert!(editor.rig_lines(floor).is_empty());
    assert!(editor.groom_lines(floor).is_empty());

    // The switchboard draws exactly what it is asked for.
    assert!(
        editor
            .character_lines(guard, None, CharacterGizmos::NONE)
            .is_empty()
    );
    let all = editor.character_lines(guard, None, CharacterGizmos::ALL);
    assert_eq!(all.len(), lines.len() + sockets.len() + rig.len());
}

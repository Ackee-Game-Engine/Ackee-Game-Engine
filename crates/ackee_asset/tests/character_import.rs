//! A production-shaped character goes through the whole asset path: written as a glTF,
//! imported, cooked, quantized and decoded, with nothing dropped on the way.

use std::path::Path;

use ackee_asset::animation::{Keyframes, MAX_JOINTS};
use ackee_asset::cooked::{decode_model, encode_model, quantize_character_meshes};
use ackee_asset::face::ARKIT_SHAPES;
use ackee_asset::test_human::{TestHumanOptions, test_human, test_human_glb};
use ackee_asset::{ModelData, export_glb, load_gltf_slice};

fn import(bytes: &[u8]) -> ModelData {
    load_gltf_slice(Path::new("human.glb"), bytes).expect("the generated human imports")
}

#[test]
fn a_150_joint_eight_influence_human_with_52_shapes_round_trips() {
    let source = test_human(TestHumanOptions::default());
    let glb = test_human_glb(TestHumanOptions::default());
    assert_eq!(glb, export_glb(&source), "the export is deterministic");
    let model = import(&glb);

    // The skeleton: every joint, in order, with its parent, pose and bind.
    let (skeleton, expected) = (
        model.skeleton.as_ref().expect("skinned"),
        source.skeleton.as_ref().unwrap(),
    );
    assert_eq!(skeleton.joints.len(), 150);
    assert_eq!(skeleton.joints, expected.joints);
    for (a, b) in skeleton.inverse_bind.iter().zip(&expected.inverse_bind) {
        assert!(a.abs_diff_eq(*b, 1e-6));
    }

    // Every primitive, every material, the variant and the credit.
    assert_eq!(model.primitives.len(), 6);
    assert_eq!(model.materials, source.materials);
    assert_eq!(model.images, source.images);
    assert_eq!(model.variants, ["Casual", "Formal"]);
    assert_eq!(model.copyright, source.copyright);
    assert_eq!(model.morph_names, ARKIT_SHAPES);
    let materials: std::collections::BTreeSet<_> =
        model.primitives.iter().filter_map(|p| p.material).collect();
    assert_eq!(materials.len(), 5, "five materials are worn");
    for (primitive, expected) in model.primitives.iter().zip(&source.primitives) {
        let (mesh, source_mesh) = (&primitive.mesh, &expected.mesh);
        assert_eq!(primitive.name, expected.name);
        assert_eq!(primitive.variant_materials, expected.variant_materials);
        assert_eq!(mesh.positions, source_mesh.positions);
        assert_eq!(mesh.normals, source_mesh.normals);
        assert_eq!(mesh.tangents, source_mesh.tangents);
        assert_eq!(mesh.indices, source_mesh.indices);
        assert_eq!(mesh.colors, source_mesh.colors);
        assert_eq!(
            mesh.cloth, source_mesh.cloth,
            "cloth paint rides in `_CLOTH`"
        );
        assert_eq!(mesh.joints, source_mesh.joints);
        assert_eq!(mesh.joints1, source_mesh.joints1);
        // The importer normalizes weights, which may move the last bit.
        for (a, b) in mesh.weights.iter().chain(&mesh.weights1).flatten().zip(
            source_mesh
                .weights
                .iter()
                .chain(&source_mesh.weights1)
                .flatten(),
        ) {
            assert!((a - b).abs() < 1e-6);
        }
        assert_eq!(
            mesh.morph_targets, source_mesh.morph_targets,
            "sparse, and intact"
        );
        assert!(
            mesh.meshlets.is_none(),
            "skinned meshes stay off the meshlet path"
        );
    }
    assert_eq!(model.primitives[0].mesh.max_influences(), 8);
    assert_eq!(model.primitives[1].mesh.morph_targets.len(), 52);
    assert_eq!(model.primitives[5].material_for(Some(1)), Some(2));
    assert_eq!(model.primitives[5].material_for(Some(0)), Some(4));
    assert_eq!(model.primitives[0].material_for(Some(1)), Some(0));

    // The clips: linear, step and cubic keys, and the face's weights.
    let walk = &model.animations[0];
    assert_eq!(walk.channels, source.animations[0].channels);
    assert!(
        walk.channels
            .iter()
            .any(|c| matches!(c.values, Keyframes::CubicRotation(_)))
    );
    assert!(walk.channels.iter().any(|c| c.step));
    let talk = &model.animations[1];
    assert!(talk.channels.is_empty());
    let mut weights = vec![0.0; 52];
    talk.sample_morphs(0.5, &mut weights);
    let jaw = model.morph_index("jawOpen").unwrap();
    assert!((weights[jaw] - 0.75).abs() < 1e-6, "{}", weights[jaw]);
    assert_eq!(weights.iter().filter(|w| **w > 0.0).count(), 2);

    // Cooking keeps all of it, bit for bit, and quantizing makes it smaller.
    let cooked = encode_model(&model);
    assert_eq!(decode_model(&cooked).unwrap(), model);
    let mut quantized = model.clone();
    quantize_character_meshes(&mut quantized);
    let small = encode_model(&quantized);
    assert_eq!(decode_model(&small).unwrap(), quantized);
    assert!(
        small.len() * 10 < cooked.len() * 9,
        "{} -> {} bytes",
        cooked.len(),
        small.len()
    );
    // A re-export of what was imported is the file again.
    assert_eq!(export_glb(&model).len(), glb.len());
}

/// Past what a `u16` joint index can address, a skeleton is refused and the message says how
/// many joints it has. Below it, a skeleton of any size imports: the 300-joint file this test
/// refused before Phase 25 is an ordinary character now.
#[test]
fn a_70000_joint_skeleton_is_refused_with_its_count() {
    let glb = test_human_glb(TestHumanOptions {
        joints: 70_000,
        segments: 3,
        ..Default::default()
    });
    let error = load_gltf_slice(Path::new("crowd/giant.glb"), &glb)
        .unwrap_err()
        .to_string();
    assert!(error.contains("70000 joints"), "{error}");
    assert!(error.contains(&MAX_JOINTS.to_string()), "{error}");
    assert!(error.contains("giant.glb"), "{error}");

    let three_hundred = test_human_glb(TestHumanOptions {
        joints: 300,
        ..Default::default()
    });
    assert_eq!(import(&three_hundred).skeleton.unwrap().joints.len(), 300);

    let at_the_limit = test_human_glb(TestHumanOptions {
        joints: MAX_JOINTS,
        segments: 3,
        ..Default::default()
    });
    let model = import(&at_the_limit);
    assert_eq!(model.skeleton.unwrap().joints.len(), MAX_JOINTS);
}

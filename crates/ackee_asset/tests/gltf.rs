use std::path::PathBuf;

use ackee_asset::{MeshData, load_gltf};

fn sample(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/assets")
        .join(name)
}

#[test]
fn loads_sample_cube_with_texture() {
    let model = load_gltf(sample("cube.gltf")).expect("sample cube loads");
    assert_eq!(model.primitives.len(), 1);
    let primitive = &model.primitives[0];
    let expected = MeshData::cube(1.0);
    assert_eq!(primitive.mesh, expected, "round-trips the generated mesh");

    let material = &model.materials[primitive.material.expect("has a material")];
    assert_eq!(material.name.as_deref(), Some("Checker"));
    let image = &model.images[material
        .base_color_texture
        .expect("has a base color texture")];
    assert_eq!((image.width, image.height), (256, 256));
    assert_eq!(image.rgba8.len(), 256 * 256 * 4);
    assert_ne!(
        image.pixel(40, 40),
        image.pixel(72, 40),
        "neighbouring tiles differ"
    );
}

#[test]
fn missing_file_is_an_error() {
    let err = load_gltf(sample("does_not_exist.gltf")).unwrap_err();
    assert!(err.to_string().contains("does_not_exist.gltf"), "{err}");
}

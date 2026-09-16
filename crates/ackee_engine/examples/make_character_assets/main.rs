//! Generates the character sample's assets in `samples/character_assets`: the skinned figure
//! (`models/character.glb`) with its idle, walk and greeting clips, the four texture maps it
//! is shaded with, and the studio environment the scene lights it by.
//!
//! Everything is procedural and deterministic — no scanned data, no downloaded assets — so
//! running this again on any machine writes the same bytes.
//!
//! cargo run --release -p ackee_engine --example make_character_assets

mod anim;
mod bake;
mod figure;
mod gltf;
mod mesh;
mod noise;
mod sky;

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/character_assets");
    let started = Instant::now();

    let skeleton = figure::skeleton();
    let figure = figure::build(&skeleton);
    println!(
        "figure: {} vertices, {} triangles, {} joints ({:.1?})",
        figure.positions.len(),
        figure.indices.len() / 3,
        skeleton.len(),
        started.elapsed()
    );

    let clips = anim::clips(&skeleton);
    let model = root.join("models/character.glb");
    write(&model, &gltf::glb(&figure, &skeleton, &clips));

    let baking = Instant::now();
    let maps = bake::bake(&figure);
    println!("baked the maps in {:.1?}", baking.elapsed());
    save(&root.join("textures/character_base_colour.png"), |path| {
        maps.base_colour.save(path)
    });
    save(&root.join("textures/character_normal.png"), |path| {
        maps.normal.save(path)
    });
    save(
        &root.join("textures/character_metallic_roughness.png"),
        |path| maps.metallic_roughness.save(path),
    );
    save(&root.join("textures/character_occlusion.png"), |path| {
        maps.occlusion.save(path)
    });

    write(&root.join("sky/studio.hdr"), &sky::hdr());
    println!("done in {:.1?}", started.elapsed());
}

fn write(path: &PathBuf, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory")).expect("create");
    std::fs::write(path, bytes).expect("write");
    println!("wrote {} ({} KiB)", path.display(), bytes.len() / 1024);
}

fn save(path: &PathBuf, encode: impl FnOnce(&PathBuf) -> Result<(), image::ImageError>) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory")).expect("create");
    encode(path).expect("encode");
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    println!("wrote {} ({} KiB)", path.display(), size / 1024);
}

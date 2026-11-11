//! Texture sets: a folder of maps named the way the libraries name them becomes a material.

use std::path::{Path, PathBuf};

use ackee_asset::ImageData;
use ackee_import::texture_set::{
    DetectOptions, MapKind, MaterialRequest, detect_folder, write_material,
};
use ackee_scene::format::MaterialDesc;
use ackee_scene::texture_settings::TextureSettings;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-texture-set-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A `size` × `size` map whose every texel is `texel`, but for a gradient in red so no two
/// maps are the same file.
fn map(path: &Path, size: u32, texel: [u8; 4]) {
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let mut t = texel;
            t[0] = t[0].wrapping_add(((x + y) % 7) as u8);
            rgba8.extend_from_slice(&t);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
    .save_png(path)
    .unwrap();
}

/// A grey map, every channel `value` but alpha.
fn grey(path: &Path, size: u32, value: u8) {
    ImageData {
        width: size,
        height: size,
        rgba8: [value, value, value, 255].repeat((size * size) as usize),
    }
    .save_png(path)
    .unwrap();
}

#[test]
fn a_poly_haven_folder_makes_the_material_a_person_would_write() {
    let download = scratch("polyhaven-download");
    let project = scratch("polyhaven-project");
    let assets = project.join("assets");
    // Two resolutions, as a download of both would have; the larger is used.
    for (resolution, size) in [("1k", 8), ("2k", 16)] {
        map(
            &download.join(format!("rock_wall_diff_{resolution}.png")),
            size,
            [120, 100, 90, 255],
        );
        map(
            &download.join(format!("rock_wall_nor_gl_{resolution}.png")),
            size,
            [128, 128, 255, 255],
        );
        map(
            &download.join(format!("rock_wall_arm_{resolution}.png")),
            size,
            [255, 200, 0, 255],
        );
        grey(
            &download.join(format!("rock_wall_disp_{resolution}.png")),
            size,
            128,
        );
    }

    let sets = detect_folder(&download, &DetectOptions::default()).unwrap();
    assert_eq!(sets.len(), 1);
    let set = &sets[0];
    assert_eq!(set.name, "rock_wall");
    assert_eq!(set.resolution, Some(2));
    assert_eq!(set.maps.len(), 4);
    assert_eq!(set.unused.len(), 4, "the 1k maps");

    let request = MaterialRequest {
        asset_root: Some(assets.clone()),
        ..MaterialRequest::new(assets.join("materials"))
    };
    let written = write_material(set, &request).unwrap();

    let by_hand = MaterialDesc::parse(
        r#"(
            base_color: (1.0, 1.0, 1.0, 1.0),
            texture: Some("materials/rock_wall_diff_2k.png"),
            metallic: 1.0,
            roughness: 1.0,
            emissive: (0.0, 0.0, 0.0),
            normal_map: Some("materials/rock_wall_nor_gl_2k.png"),
            metallic_roughness_map: Some("materials/rock_wall_arm_2k.png"),
            occlusion_map: Some("materials/rock_wall_arm_2k.png"),
            height_map: Some("materials/rock_wall_disp_2k.png"),
        )"#,
        Path::new("by_hand.material.ron"),
    )
    .unwrap();
    assert_eq!(written.desc, by_hand);
    assert_eq!(
        written.material,
        assets.join("materials/rock_wall.material.ron")
    );
    assert_eq!(MaterialDesc::load(&written.material).unwrap(), by_hand);
    for file in [
        "rock_wall_diff_2k.png",
        "rock_wall_nor_gl_2k.png",
        "rock_wall_arm_2k.png",
    ] {
        assert_eq!(
            std::fs::read(assets.join("materials").join(file)).unwrap(),
            std::fs::read(download.join(file)).unwrap(),
            "{file} is copied as it is"
        );
    }
    assert!(!assets.join("materials/rock_wall_diff_1k.png").exists());
    assert_eq!(written.written.len(), 5);

    // Again: the same bytes, so nothing is in the way, and nothing is written.
    let before = std::fs::read(&written.material).unwrap();
    assert!(write_material(set, &request).unwrap().written.is_empty());
    assert_eq!(std::fs::read(&written.material).unwrap(), before);

    // But a file of the user's own is not written over.
    std::fs::write(&written.material, "(roughness: 0.2)").unwrap();
    assert!(write_material(set, &request).is_err());
    assert_eq!(
        std::fs::read_to_string(&written.material).unwrap(),
        "(roughness: 0.2)"
    );
}

#[test]
fn separate_maps_are_packed_in_gltf_order_and_a_directx_normal_is_flipped() {
    let download = scratch("ambientcg-download");
    let assets = scratch("ambientcg-assets");
    map(
        &download.join("Metal012_2K-PNG_Color.png"),
        8,
        [200, 180, 150, 255],
    );
    map(
        &download.join("Metal012_2K-PNG_NormalDX.png"),
        8,
        [128, 100, 255, 255],
    );
    grey(&download.join("Metal012_2K-PNG_Roughness.png"), 8, 60);
    grey(&download.join("Metal012_2K-PNG_Metalness.png"), 8, 250);
    grey(
        &download.join("Metal012_2K-PNG_AmbientOcclusion.png"),
        8,
        180,
    );
    std::fs::write(download.join("Metal012.usdc"), b"not an image").unwrap();

    let sets = detect_folder(&download, &DetectOptions::default()).unwrap();
    assert_eq!(sets.len(), 1);
    let set = &sets[0];
    assert_eq!(
        set.maps[&MapKind::NormalDirectX],
        download.join("Metal012_2K-PNG_NormalDX.png")
    );

    let request = MaterialRequest {
        name: Some("brushed".into()),
        asset_root: Some(assets.clone()),
        ..MaterialRequest::new(&assets)
    };
    let written = write_material(set, &request).unwrap();
    let desc = &written.desc;
    assert_eq!(
        desc.metallic_roughness_map.as_deref(),
        Some("brushed_orm.png")
    );
    assert_eq!(desc.occlusion_map.as_deref(), Some("brushed_orm.png"));
    assert_eq!((desc.metallic, desc.roughness), (1.0, 1.0));
    let orm = ackee_asset::load_image(assets.join("brushed_orm.png")).unwrap();
    assert_eq!(
        orm.pixel(3, 5),
        [180, 60, 250, 255],
        "occlusion, roughness, metallic"
    );

    // The normal map comes with the settings that turn it the right way up.
    assert_eq!(
        desc.normal_map.as_deref(),
        Some("Metal012_2K-PNG_NormalDX.png")
    );
    let settings = TextureSettings::load_for(&assets.join("Metal012_2K-PNG_NormalDX.png")).unwrap();
    assert!(settings.flip_green);
    assert!(written.notes.iter().any(|n| n.contains("DirectX")));

    // Deterministic: a second set of the same maps written elsewhere is the same bytes.
    let again = scratch("ambientcg-again");
    let request = MaterialRequest {
        name: Some("brushed".into()),
        asset_root: Some(again.clone()),
        ..MaterialRequest::new(&again)
    };
    write_material(set, &request).unwrap();
    for file in [
        "brushed_orm.png",
        "brushed.material.ron",
        "Metal012_2K-PNG_NormalDX.png.texture.ron",
    ] {
        assert_eq!(
            std::fs::read(assets.join(file)).unwrap(),
            std::fs::read(again.join(file)).unwrap(),
            "{file}"
        );
    }
}

#[test]
fn an_opacity_map_becomes_the_base_colours_alpha() {
    let download = scratch("opacity");
    map(&download.join("Leaf_Albedo.png"), 4, [40, 120, 30, 255]);
    grey(&download.join("Leaf_Opacity.png"), 4, 0);
    let sets = detect_folder(&download, &DetectOptions::default()).unwrap();
    let assets = scratch("opacity-assets");
    let written = write_material(
        &sets[0],
        &MaterialRequest {
            asset_root: Some(assets.clone()),
            ..MaterialRequest::new(&assets)
        },
    )
    .unwrap();
    assert_eq!(
        written.desc.template,
        ackee_scene::format::MaterialTemplate::Masked
    );
    let color = ackee_asset::load_image(assets.join("Leaf_color.png")).unwrap();
    assert_eq!(color.pixel(0, 0), [40, 120, 30, 0]);
}

/// Phase 57b: a set whose maps are packed (occlusion, roughness and metallic into one, opacity
/// into the base colour's alpha) writes the same files when packed on the GPU with `--verify`
/// as on the CPU. Skipped where there is no GPU, unless `ACKEE_REQUIRE_GPU=1`.
#[test]
fn packing_on_the_gpu_writes_the_same_files() {
    if ackee_gpu_jobs::GpuJobs::for_tests().is_none() {
        return;
    }
    let download = scratch("gpu-pack-download");
    map(&download.join("Plank_Color.png"), 24, [150, 110, 70, 255]);
    grey(&download.join("Plank_Opacity.png"), 12, 200);
    grey(&download.join("Plank_Roughness.png"), 24, 170);
    grey(&download.join("Plank_Metalness.png"), 8, 10);
    grey(&download.join("Plank_AmbientOcclusion.png"), 16, 230);
    let sets = detect_folder(&download, &DetectOptions::default()).unwrap();
    let set = &sets[0];
    let mut written = Vec::new();
    for (name, device, verify) in [
        ("gpu-pack-cpu", ackee_gpu_jobs::ToolDevice::Cpu, false),
        ("gpu-pack-gpu", ackee_gpu_jobs::ToolDevice::Gpu, true),
    ] {
        let into = scratch(name);
        let request = MaterialRequest {
            asset_root: Some(into.clone()),
            device,
            verify,
            ..MaterialRequest::new(&into)
        };
        written.push((into.clone(), write_material(set, &request).unwrap()));
    }
    let (cpu_dir, cpu) = &written[0];
    let (gpu_dir, gpu) = &written[1];
    assert_eq!(cpu.desc, gpu.desc);
    for file in ["Plank_orm.png", "Plank_color.png", "Plank.material.ron"] {
        assert_eq!(
            std::fs::read(cpu_dir.join(file)).unwrap(),
            std::fs::read(gpu_dir.join(file)).unwrap(),
            "{file}"
        );
    }
}

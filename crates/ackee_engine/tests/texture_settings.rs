//! Texture settings files through the cook and the loose load: a DirectX normal map flipped by
//! its settings is its OpenGL twin either way, a Downlevel size limit halves a texture on that
//! tier alone, an EXR emissive map cooks to BC6H, and a broken settings file fails the cook.
//! And the cook's split for texture streaming (Phase 28i): a large texture's top levels become
//! side entries, which read back as the whole texture, and identical ones are stored once.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{ColorSpace, ImageData, TextureData, TextureEncoding, cooked};
use ackee_engine::cook::{CookKind, CookOptions, cook};
use ackee_engine::scene::format::MaterialDesc;
use ackee_engine::texture_settings::load_material_texture;
use ackee_engine::vfs;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("texture-settings")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::create_dir_all(dir.join("materials")).unwrap();
    dir
}

/// A smooth, slightly noisy picture.
fn picture(size: u32) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let noise = ((x * 7 + y * 13) % 5) as u8;
            rgba8.extend_from_slice(&[
                ((x * 255 / size) as u8).saturating_add(noise),
                (y * 255 / size) as u8,
                200 + noise,
                255,
            ]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

fn material(root: &Path, name: &str, desc: MaterialDesc) {
    std::fs::write(
        root.join(format!("materials/{name}.material.ron")),
        desc.to_ron(),
    )
    .unwrap();
}

fn cook_pack(root: &Path, compress_textures: bool) -> (vfs::Pack, ackee_engine::cook::CookReport) {
    let (pack, report) = cook(&CookOptions {
        root: root.to_owned(),
        compress_textures,
        ..Default::default()
    })
    .unwrap();
    (vfs::Pack::from_bytes(pack.to_bytes()).unwrap(), report)
}

fn cooked_texture(pack: &vfs::Pack, name: &str) -> ackee_engine::asset::CookedTexture {
    cooked::decode_texture(&pack.read(name).unwrap().unwrap()).unwrap()
}

/// A material texture of 512² cooks to a streamed texture: its tail and the hashes of its two
/// top levels under its own name, the levels as side entries beside it. Read back through the
/// VFS -- the loose load a game makes from a pack -- it is exactly the whole texture a cook
/// without streaming writes; and two identical textures store their levels once.
#[test]
fn a_large_texture_cooks_to_side_entries_that_read_back_whole() {
    let root = scratch("streamed");
    let image = picture(512);
    image.save_png(root.join("textures/wall.png")).unwrap();
    image.save_png(root.join("textures/wall_copy.png")).unwrap();
    picture(128)
        .save_png(root.join("textures/small.png"))
        .unwrap();
    for name in ["wall", "wall_copy", "small"] {
        material(
            &root,
            name,
            MaterialDesc {
                texture: Some(format!("textures/{name}.png")),
                ..Default::default()
            },
        );
    }
    let (whole, _) = cook(&CookOptions {
        root: root.clone(),
        stream_textures: false,
        ..Default::default()
    })
    .unwrap();
    let whole = vfs::Pack::from_bytes(whole.to_bytes()).unwrap();
    let expected = cooked_texture(&whole, "textures/wall.png");
    assert_eq!(expected.levels.len(), 10);
    assert!(!whole.contains("textures/wall.png.m0"));

    let (writer, report) = cook(&CookOptions {
        root: root.clone(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        report.count(CookKind::TextureLevel),
        4,
        "two levels each, two textures"
    );
    let bytes = writer.to_bytes();
    let pack = vfs::Pack::from_bytes(bytes.clone()).unwrap();
    for name in ["textures/wall.png.m0", "textures/wall.png.m1"] {
        assert!(pack.contains(name), "{name}");
    }
    assert!(
        !pack.contains("textures/wall.png.m2"),
        "the 128² level is the tail"
    );
    assert!(
        !pack.contains("textures/small.png.m0"),
        "a 128² texture is all tail"
    );
    assert!(cooked::decode_texture(&pack.read("textures/small.png").unwrap().unwrap()).is_ok());
    // The copy's levels are the same bytes, stored once.
    for level in ["m0", "m1"] {
        let entry = |texture: &str| {
            pack.entry(&format!("textures/{texture}.png.{level}"))
                .unwrap()
        };
        assert_eq!(
            entry("wall").offset(),
            entry("wall_copy").offset(),
            "{level}"
        );
    }

    // Mounted, the texture loads as streamed and reads back whole.
    let mounted = root.join("mounted");
    vfs::mount(&mounted, pack);
    let loaded =
        load_material_texture(&mounted.join("textures/wall.png"), ColorSpace::Srgb, false).unwrap();
    let TextureData::Streamed(streamed) = &loaded.data else {
        panic!("a streamed texture loads as one");
    };
    assert_eq!(streamed.streamed(), 2);
    assert_eq!(streamed.to_cooked().unwrap(), expected);
    vfs::unmount(&mounted);
}

#[test]
fn a_directx_normal_map_flipped_by_its_settings_is_its_opengl_twin() {
    let root = scratch("flip");
    let opengl = picture(32);
    let mut directx = opengl.clone();
    for texel in directx.rgba8.as_chunks_mut::<4>().0 {
        texel[1] = 255 - texel[1];
    }
    opengl.save_png(root.join("textures/gl.png")).unwrap();
    directx.save_png(root.join("textures/dx.png")).unwrap();
    std::fs::write(
        root.join("textures/dx.png.texture.ron"),
        "(flip_green: true)",
    )
    .unwrap();
    for name in ["gl", "dx"] {
        material(
            &root,
            name,
            MaterialDesc {
                normal_map: Some(format!("textures/{name}.png")),
                ..Default::default()
            },
        );
    }

    for compress in [true, false] {
        let (pack, report) = cook_pack(&root, compress);
        let (gl, dx) = (
            cooked_texture(&pack, "textures/gl.png"),
            cooked_texture(&pack, "textures/dx.png"),
        );
        assert_eq!(dx, gl, "compress: {compress}");
        let expected = if compress {
            TextureEncoding::Bc5
        } else {
            TextureEncoding::Rgba8
        };
        assert_eq!(dx.encoding, expected);
        // The settings go into the pack beside their texture.
        assert_eq!(report.count(CookKind::TextureSettings), 1);
        assert!(pack.contains("textures/dx.png.texture.ron"));
    }

    // Loose, the OpenGL map is the plain image the renderer builds a chain for, and the
    // DirectX one arrives as that chain, already flipped.
    let gl =
        load_material_texture(&root.join("textures/gl.png"), ColorSpace::Linear, false).unwrap();
    let dx =
        load_material_texture(&root.join("textures/dx.png"), ColorSpace::Linear, false).unwrap();
    let TextureData::Image(gl) = gl.data else {
        panic!("a texture with no settings loads as it always has");
    };
    let TextureData::Cooked(dx) = dx.data else {
        panic!("a texture with settings is processed");
    };
    let chain = gl.mip_chain(ColorSpace::Linear);
    assert_eq!(dx.levels.len(), chain.len());
    for (level, image) in dx.levels.iter().zip(&chain) {
        assert_eq!(*level, image.rgba8);
    }

    // And from a mounted pack, the flip was the cook's, so the two load alike.
    let (pack, _) = cook_pack(&root, true);
    let mounted = root.join("mounted");
    vfs::mount(&mounted, pack);
    let load = |name: &str| {
        load_material_texture(&mounted.join(name), ColorSpace::Linear, false)
            .unwrap()
            .data
    };
    assert_eq!(load("textures/dx.png"), load("textures/gl.png"));
    vfs::unmount(&mounted);
}

#[test]
fn a_downlevel_size_limit_halves_a_texture_and_leaves_full_alone() {
    // A stand-in for an 8K texture; the halving is the same at any power of two.
    let root = scratch("limit");
    let image = picture(64);
    image.save_png(root.join("textures/big.png")).unwrap();
    std::fs::write(
        root.join("textures/big.png.texture.ron"),
        "(max_size: (downlevel: Some(32)))",
    )
    .unwrap();
    image.save_png(root.join("textures/capped.png")).unwrap();
    std::fs::write(
        root.join("textures/capped.png.texture.ron"),
        "(max_size: (full: Some(32)))",
    )
    .unwrap();
    for name in ["big", "capped"] {
        material(
            &root,
            name,
            MaterialDesc {
                texture: Some(format!("textures/{name}.png")),
                ..Default::default()
            },
        );
    }

    let (pack, _) = cook_pack(&root, true);
    let full = cooked_texture(&pack, "textures/big.png");
    assert_eq!((full.width, full.height, full.levels.len()), (64, 64, 7));
    // A Full limit is the cook's: the pack holds the smaller texture for both tiers.
    let capped = cooked_texture(&pack, "textures/capped.png");
    assert_eq!((capped.width, capped.height), (32, 32));
    assert_eq!(capped.levels, full.levels[1..]);

    let mounted = root.join("mounted");
    vfs::mount(&mounted, pack);
    let size = |downlevel: bool| {
        let texture = load_material_texture(
            &mounted.join("textures/big.png"),
            ColorSpace::Srgb,
            downlevel,
        )
        .unwrap();
        let TextureData::Cooked(texture) = texture.data else {
            panic!("the pack holds a cooked texture");
        };
        texture
    };
    assert_eq!(size(false), full);
    let downlevel = size(true);
    assert_eq!((downlevel.width, downlevel.height), (32, 32));
    assert_eq!(downlevel.levels, full.levels[1..]);
    vfs::unmount(&mounted);

    // Loose, the same: the whole texture on Full, half of it on Downlevel.
    for (downlevel, expected) in [(false, 64), (true, 32)] {
        let texture =
            load_material_texture(&root.join("textures/big.png"), ColorSpace::Srgb, downlevel)
                .unwrap();
        assert_eq!(texture.data.width(), expected);
        assert_eq!(texture.data.height(), expected);
    }
}

#[test]
fn an_exr_emissive_map_cooks_to_bc6h() {
    let root = scratch("exr");
    let size = 16u32;
    let texels: Vec<f32> = (0..size * size)
        .flat_map(|i| {
            let glow = 6.0 * (i % size) as f32 / size as f32;
            [glow, 0.5 * glow, 0.2 * glow, 1.0]
        })
        .collect();
    let mut exr = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba32F(image::Rgba32FImage::from_raw(size, size, texels).unwrap())
        .write_to(&mut exr, image::ImageFormat::OpenExr)
        .unwrap();
    std::fs::write(root.join("textures/glow.exr"), exr.into_inner()).unwrap();
    material(
        &root,
        "lamp",
        MaterialDesc {
            emissive_map: Some("textures/glow.exr".into()),
            emissive: [1.0; 3],
            ..Default::default()
        },
    );
    let (pack, _) = cook_pack(&root, true);
    assert_eq!(
        cooked_texture(&pack, "textures/glow.exr").encoding,
        TextureEncoding::Bc6h
    );
    // Loose, it is the same picture uncompressed, still brighter than white.
    let loose =
        load_material_texture(&root.join("textures/glow.exr"), ColorSpace::Srgb, false).unwrap();
    let TextureData::Cooked(loose) = loose.data else {
        panic!("a floating-point source is processed");
    };
    assert_eq!(loose.encoding, TextureEncoding::Rgba16f);
}

#[test]
fn broken_or_orphaned_settings_fail_the_cook() {
    let root = scratch("broken");
    picture(8).save_png(root.join("textures/a.png")).unwrap();
    material(
        &root,
        "a",
        MaterialDesc {
            texture: Some("textures/a.png".into()),
            ..Default::default()
        },
    );
    std::fs::write(
        root.join("textures/a.png.texture.ron"),
        "(compression: Bc5, color_space: Srgb)",
    )
    .unwrap();
    let cook_error = |root: &Path| match cook(&CookOptions {
        root: root.to_owned(),
        ..Default::default()
    }) {
        Ok(_) => panic!("the cook fails"),
        Err(error) => error,
    };
    let error = cook_error(&root);
    assert!(
        error.contains("a.png.texture.ron") && error.contains("compression"),
        "{error}"
    );

    std::fs::remove_file(root.join("textures/a.png.texture.ron")).unwrap();
    std::fs::write(
        root.join("textures/gone.png.texture.ron"),
        "(flip_green: true)",
    )
    .unwrap();
    let error = cook_error(&root);
    assert!(error.contains("gone.png"), "{error}");
}

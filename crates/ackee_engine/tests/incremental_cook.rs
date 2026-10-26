//! The incremental cook and the asset database at cook time (Phase 73a, 73d, 73e).
//!
//! - A second cook of an unchanged project cooks nothing and writes a byte-identical pack, the
//!   same pack a cook without a cache writes.
//! - Changing one texture re-cooks it and the assets that reach it, and nothing else; the report
//!   counts the hits and misses.
//! - A second machine with an empty cache of its own cooks nothing either, from a shared one.
//! - Ids written into every asset (headers and side-cars) change no cooked byte.
//! - A reference whose path and id are both gone fails the cook naming the file and its line.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_engine::assetdb::{self, DerivedDataCache, Registry};
use ackee_engine::cook::{CookOptions, CookReport, cook_to_file};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_string_lossy() == "saves" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(name));
        } else {
            std::fs::copy(&path, to.join(name)).unwrap();
        }
    }
}

fn png(rgb: [u8; 3]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(16, 16, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

/// The demo's assets, with a material file that uses a texture of its own and a prefab that
/// uses the material, so a change has dependents two steps away.
fn project(name: &str) -> PathBuf {
    let dir = support::scratch("incremental_cook", name);
    let assets = dir.join("assets");
    copy_dir(&support::root().join("samples/demo_assets"), &assets);
    std::fs::write(assets.join("textures/bricks.png"), png([180, 70, 40])).unwrap();
    std::fs::write(
        assets.join("materials/bricks.material.ron"),
        "(\n    texture: Some(\"textures/bricks.png\"),\n    roughness: 0.9,\n)\n",
    )
    .unwrap();
    std::fs::write(
        assets.join("prefabs/wall.ron"),
        "(\n    name: Some(\"Wall\"),\n    mesh: Some(Cube),\n    material: Some((asset: Some(\"materials/bricks.material.ron\"))),\n)\n",
    )
    .unwrap();
    assets
}

fn options(assets: &Path, cache: Option<DerivedDataCache>) -> CookOptions {
    CookOptions {
        root: assets.to_owned(),
        scene: Some(assets.join("level.ron")),
        input: Some(assets.join("input.ron")),
        derived_data: cache,
        ..Default::default()
    }
}

fn cook(options: &CookOptions, pack: &Path) -> (CookReport, Vec<u8>) {
    let report = cook_to_file(options, pack).unwrap_or_else(|e| panic!("{e}"));
    (report, std::fs::read(pack).unwrap())
}

/// The sources the cook looked at: every file it packed one or more entries for.
fn sources(report: &CookReport) -> usize {
    report.cache.hits + report.cache.misses
}

#[test]
fn a_second_cook_does_no_work_and_writes_the_same_pack() {
    let assets = project("second");
    let scratch = assets.parent().unwrap();
    let cache = DerivedDataCache::new(scratch.join("ddc"), None);

    let (plain, plain_pack) = cook(&options(&assets, None), &scratch.join("plain.ackpak"));
    assert_eq!(plain.cache, Default::default(), "no cache, no counts");

    let (first, first_pack) = cook(
        &options(&assets, Some(cache.clone())),
        &scratch.join("first.ackpak"),
    );
    assert_eq!(first.cache.hits, 0);
    assert!(first.cache.misses > 10, "{:?}", first.cache);
    assert_eq!(first_pack, plain_pack, "a cache changes nothing it writes");

    let (second, second_pack) = cook(
        &options(&assets, Some(cache)),
        &scratch.join("second.ackpak"),
    );
    assert_eq!(second.cache.misses, 0, "nothing was cooked again");
    assert_eq!(second.cache.hits, first.cache.misses);
    assert_eq!(second.cached.len(), second.cache.hits);
    assert_eq!(second_pack, first_pack, "byte for byte");
    assert_eq!(second.files, first.files);
}

#[test]
fn changing_one_texture_recooks_it_and_its_dependents_only() {
    let assets = project("one_texture");
    let scratch = assets.parent().unwrap();
    let cache = DerivedDataCache::new(scratch.join("ddc"), None);
    let (first, _) = cook(
        &options(&assets, Some(cache.clone())),
        &scratch.join("first.ackpak"),
    );

    std::fs::write(assets.join("textures/bricks.png"), png([40, 90, 200])).unwrap();
    let registry = Registry::build(&assets).unwrap();
    let mut expected: BTreeSet<String> = registry
        .dependents_closure("textures/bricks.png")
        .into_iter()
        .collect();
    expected.insert("textures/bricks.png".into());
    assert!(expected.contains("materials/bricks.material.ron"));
    assert!(expected.contains("prefabs/wall.ron"), "{expected:?}");

    let (second, second_pack) = cook(
        &options(&assets, Some(cache)),
        &scratch.join("second.ackpak"),
    );
    let all: BTreeSet<String> = first.cached.iter().cloned().collect::<BTreeSet<_>>();
    assert!(all.is_empty(), "the first cook had nothing cached");
    let cached: BTreeSet<String> = second.cached.iter().cloned().collect();
    assert_eq!(second.cache.misses, expected.len(), "{expected:?}");
    assert_eq!(sources(&second), sources(&first));
    for name in &expected {
        assert!(!cached.contains(name), "{name} was cooked again");
    }
    // And the pack is the one a cook from nothing writes now.
    let (_, fresh) = cook(&options(&assets, None), &scratch.join("fresh.ackpak"));
    assert_eq!(second_pack, fresh);
}

#[test]
fn a_shared_cache_serves_a_second_machine() {
    let assets = project("shared");
    let scratch = assets.parent().unwrap();
    // The share stands in for a network drive: a directory of its own.
    let shared = scratch.join("network_share");
    let (first, pack) = cook(
        &options(
            &assets,
            Some(DerivedDataCache::new(
                scratch.join("one"),
                Some(shared.clone()),
            )),
        ),
        &scratch.join("one.ackpak"),
    );
    let (second, second_pack) = cook(
        &options(
            &assets,
            Some(DerivedDataCache::new(scratch.join("two"), Some(shared))),
        ),
        &scratch.join("two.ackpak"),
    );
    assert_eq!(second.cache.misses, 0);
    assert_eq!(second.cache.shared_hits, first.cache.misses);
    assert_eq!(second_pack, pack);
}

/// Every id written down -- headers on the RON files, side-cars beside the rest -- and the pack
/// is the pack it was: headers are stripped and side-cars are not packed.
#[test]
fn written_ids_change_no_cooked_byte() {
    let assets = project("ids");
    let scratch = assets.parent().unwrap();
    let (before, pack) = cook(&options(&assets, None), &scratch.join("before.ackpak"));
    let registry = Registry::build(&assets).unwrap();
    let changes = assetdb::ops::plan_assign_ids(&registry);
    assert!(changes.len() > 20, "{} changes", changes.len());
    for change in &changes {
        assetdb::ops::write_change(&assets, change).unwrap();
    }
    let level = std::fs::read_to_string(assets.join("level.ron")).unwrap();
    assert!(
        level.starts_with("//@ ("),
        "{}",
        &level[..200.min(level.len())]
    );
    assert!(assets.join("textures/grid.png.meta.ron").is_file());
    let (after, after_pack) = cook(&options(&assets, None), &scratch.join("after.ackpak"));
    assert_eq!(after_pack, pack);
    assert_eq!(after.files, before.files);
    assert!(
        after
            .skipped
            .iter()
            .any(|(name, why)| name == "textures/grid.png.meta.ron" && why.contains("metadata"))
    );
}

#[test]
fn a_reference_to_a_missing_id_fails_the_cook_with_its_file_and_line() {
    let assets = project("missing_id");
    let registry = Registry::build(&assets).unwrap();
    for change in assetdb::ops::plan_assign_ids(&registry) {
        assetdb::ops::write_change(&assets, &change).unwrap();
    }
    std::fs::remove_file(assets.join("textures/bricks.png")).unwrap();
    std::fs::remove_file(assets.join("textures/bricks.png.meta.ron")).unwrap();
    let error = cook_to_file(
        &options(&assets, None),
        &assets.parent().unwrap().join("x.ackpak"),
    )
    .unwrap_err();
    let material = std::fs::read_to_string(assets.join("materials/bricks.material.ron")).unwrap();
    let line = material
        .lines()
        .position(|l| l.contains("\"textures/bricks.png\"") && !l.starts_with("//@"))
        .unwrap()
        + 1;
    assert!(
        error.contains(&format!("materials/bricks.material.ron:{line}:")),
        "{error}"
    );
    assert!(error.contains("textures/bricks.png"), "{error}");
    assert!(error.contains("no asset has its id"), "{error}");
}

#[test]
fn validation_warnings_reach_the_report_and_can_fail_the_cook() {
    let assets = project("validation");
    let mut options = options(&assets, None);
    options
        .validation
        .naming
        .patterns
        .insert("material".into(), "m_*".into());
    let report = cook_to_file(&options, &assets.parent().unwrap().join("v.ackpak")).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.starts_with("materials/bricks.material.ron:") && w.contains("m_bricks")),
        "{:?}",
        report.warnings
    );
    options.validation.validation_errors = true;
    let error = cook_to_file(&options, &assets.parent().unwrap().join("v.ackpak")).unwrap_err();
    assert!(error.contains("stop the cook"), "{error}");
}
